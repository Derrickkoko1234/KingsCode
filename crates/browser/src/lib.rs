//! Daemon-hosted Chromium CDP runtime for KingsCode's shared server browser and agent browser
//! automation tools.

pub mod ax_tree;
pub mod binary;
pub mod cdp;
pub mod locators;
pub mod manager;
pub mod tab;
pub mod types;
pub mod url_policy;

pub use binary::{ResolvedBrowserBinary, discover_local_browser, ensure_browser_binary};
pub use manager::{
    BrowserManager, DEFAULT_PROFILE_ID, INCOGNITO_PROFILE_ID, MAX_OPEN_TABS, OpenTabOptions,
};
pub use tab::BrowserTab;
pub use types::{
    ActionEvent, ActiveFileChooser, ActiveJsDialog, AutomationSnapshotResult, BrowserError,
    BrowserProfileInfo, ConsoleEntry, DEFAULT_VIEWPORT_HEIGHT, DEFAULT_VIEWPORT_WIDTH,
    LoadErrorInfo, NetworkEntry, PreviewEvent, PreviewFileDownload, PreviewListResult,
    PreviewNavStatus, PreviewRenderedViewportSize, PreviewResizeEventRequest, PreviewRevealRequest,
    PreviewSessionSnapshot, PreviewViewportSetting, RecordedDownload, SnapshotScreenshot,
    TabControlOwner, TabStreamPacket, now_iso_utc, preset_dimensions,
};
pub use url_policy::{
    PREVIEW_URL_MAX_LENGTH, UrlPolicyError, normalize_environment_port_url, normalize_preview_url,
};

#[cfg(test)]
mod integration_tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use crate::{
        BrowserManager, OpenTabOptions, PreviewViewportSetting, TabControlOwner,
        discover_local_browser,
    };

    #[tokio::test]
    async fn headless_chromium_end_to_end_navigation_click_type_and_snapshot() {
        let tmp = match tempfile::tempdir() {
            Ok(d) => d,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        if discover_local_browser(tmp.path()).is_none() {
            // Skip gracefully on CI runners without a local browser binary.
            return;
        }

        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(err) => panic!("bind failed: {err}"),
        };
        let addr = match listener.local_addr() {
            Ok(a) => a,
            Err(err) => panic!("local_addr failed: {err}"),
        };

        let server = tokio::spawn(async move {
            let html = r#"<!doctype html>
<html>
<head><title>KingsCode Test Page</title></head>
<body>
  <h1>Browser Tool Smoke Test</h1>
  <label for="name">Your Name</label>
  <input id="name" type="text" placeholder="Enter name" />
  <button id="go" onclick="document.getElementById('out').textContent = 'Hello ' + document.getElementById('name').value; console.log('clicked-go');">Greet</button>
  <p id="out">Idle</p>
</body>
</html>"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                html.len(),
                html
            );
            for _ in 0..4 {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf).await;
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                }
            }
        });

        let manager = BrowserManager::new(tmp.path().to_path_buf());
        let url = format!("http://127.0.0.1:{}/", addr.port());
        let opened = manager
            .open_tab(OpenTabOptions {
                thread_id: "thread-1".to_string(),
                url: Some(url.clone()),
                viewport: PreviewViewportSetting::Fill {},
                color_scheme: "system".to_string(),
                zoom_factor: 1.0,
                profile_id: None,
                reveal: true,
                initial_owner: TabControlOwner::Agent,
                automation_owner: Some("agent-1".to_string()),
            })
            .await;

        let (tab, _) = match opened {
            Ok(pair) => pair,
            Err(err) => panic!("open_tab failed: {err}"),
        };

        if let Err(err) = tab
            .act_type(Some("label=Your Name"), None, "Ada", true, Some(5_000))
            .await
        {
            panic!("act_type failed: {err}");
        }
        if let Err(err) = tab
            .act_click(
                Some("role=button[name=\"Greet\"]"),
                None,
                "left",
                1,
                Some(5_000),
            )
            .await
        {
            panic!("act_click failed: {err}");
        }
        if let Err(err) = tab
            .wait_for(None, Some("Hello Ada"), None, Some(5_000))
            .await
        {
            panic!("wait_for failed: {err}");
        }

        let snap = match tab.capture_snapshot(true).await {
            Ok(s) => s,
            Err(err) => panic!("capture_snapshot failed: {err}"),
        };

        assert_eq!(snap.title, "KingsCode Test Page");
        assert!(snap.visible_text.contains("Hello Ada"));
        assert!(!snap.screenshot.data.is_empty());
        assert!(
            snap.console_entries
                .iter()
                .any(|c| c.text.contains("clicked-go"))
        );

        manager.shutdown().await;
        server.abort();
    }
}
