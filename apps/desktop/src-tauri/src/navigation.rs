use url::Url;

/// Reserved RFC 2606 `.invalid` host used by the injected element picker script to deliver
/// pick/cancel payloads back to the host via `on_navigation` without opening Tauri IPC to
/// untrusted preview pages. Navigation to this host is always denied.
pub const PREVIEW_PICK_SENTINEL_HOST: &str = "kingscode-pick.invalid";

/// Returns whether `url` is the reserved element-picker sentinel callback URL.
pub fn is_preview_pick_sentinel_url(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str() == Some(PREVIEW_PICK_SENTINEL_HOST)
}

/// Checks whether top-level WebView navigation to `url` is allowed.
///
/// Only KingsCode's bundled Tauri app origins are permitted in release builds.
/// In debug builds, the Vite dev server on `http://127.0.0.1:5733` is also allowed.
pub fn is_allowed_navigation_url(url: &Url, is_debug: bool) -> bool {
    let scheme = url.scheme();
    let host = url.host_str();

    let is_tauri_origin = matches!(
        (scheme, host),
        ("tauri", Some("localhost")) | ("http" | "https", Some("tauri.localhost"))
    );
    if is_tauri_origin {
        return true;
    }

    if is_debug {
        let is_vite_dev = scheme == "http" && host == Some("127.0.0.1") && url.port() == Some(5733);
        if is_vite_dev {
            return true;
        }
    }

    false
}

/// Validates an external URL before opening it in the OS browser.
///
/// Strictly permits `http:` and `https:` URLs with a non-empty host so `file://`,
/// `javascript:`, `data:`, and custom schemes cannot be triggered from WebView content.
pub fn validate_external_http_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("External URL cannot be empty".to_string());
    }

    let parsed = match Url::parse(trimmed) {
        Ok(url) => url,
        Err(err) => return Err(format!("Invalid external URL: {err}")),
    };

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "Disallowed URL scheme '{other}'; only http and https are permitted"
            ));
        }
    }

    if !parsed.has_host() {
        return Err("External URL must include a host".to_string());
    }

    Ok(parsed)
}

/// Checks whether a preview child webview may navigate to `url`.
///
/// Permits only `http:` and `https:` URLs with a host (excluding the reserved element-picker
/// sentinel host), plus exact `about:blank`.
/// Blocks `file:`, `javascript:`, `data:`, `tauri:`, `kingscode:`, and every other scheme.
pub fn is_allowed_preview_navigation_url(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.has_host() && url.host_str() != Some(PREVIEW_PICK_SENTINEL_HOST),
        "about" => url.path() == "blank" && url.query().is_none() && url.fragment().is_none(),
        _ => false,
    }
}

/// Parses and validates a URL requested for a preview child webview.
pub fn validate_preview_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Preview URL cannot be empty".to_string());
    }

    let parsed = match Url::parse(trimmed) {
        Ok(url) => url,
        Err(err) => return Err(format!("Invalid preview URL: {err}")),
    };

    if !is_allowed_preview_navigation_url(&parsed) {
        return Err(format!(
            "Disallowed preview URL scheme '{}'; only http, https, and about:blank are permitted",
            parsed.scheme()
        ));
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::{
        is_allowed_navigation_url, is_allowed_preview_navigation_url, validate_external_http_url,
        validate_preview_url,
    };
    use url::Url;

    fn parse_test_url(raw: &str) -> Url {
        match Url::parse(raw) {
            Ok(url) => url,
            Err(err) => panic!("failed to parse test URL '{raw}': {err}"),
        }
    }

    #[test]
    fn allows_tauri_bundled_origins_in_release() {
        assert!(is_allowed_navigation_url(
            &parse_test_url("tauri://localhost/index.html"),
            false
        ));
        assert!(is_allowed_navigation_url(
            &parse_test_url("https://tauri.localhost/"),
            false
        ));
        assert!(is_allowed_navigation_url(
            &parse_test_url("http://tauri.localhost/index.html"),
            false
        ));
    }

    #[test]
    fn allows_vite_dev_origin_only_in_debug() {
        let dev_url = parse_test_url("http://127.0.0.1:5733/");
        assert!(is_allowed_navigation_url(&dev_url, true));
        assert!(!is_allowed_navigation_url(&dev_url, false));

        let wrong_port = parse_test_url("http://127.0.0.1:5734/");
        assert!(!is_allowed_navigation_url(&wrong_port, true));

        let localhost_name = parse_test_url("http://localhost:5733/");
        assert!(!is_allowed_navigation_url(&localhost_name, true));
    }

    #[test]
    fn denies_external_and_file_top_level_navigation() {
        assert!(!is_allowed_navigation_url(
            &parse_test_url("https://example.com"),
            true
        ));
        assert!(!is_allowed_navigation_url(
            &parse_test_url("file:///Applications/Calculator.app"),
            true
        ));
        assert!(!is_allowed_navigation_url(
            &parse_test_url("data:text/html,<script>alert(1)</script>"),
            true
        ));
    }

    #[test]
    fn validates_external_http_and_https_urls_only() {
        match validate_external_http_url("https://github.com/Derrickkoko1234/KingsCode") {
            Ok(url) => assert_eq!(url.scheme(), "https"),
            Err(err) => panic!("expected https URL to be accepted: {err}"),
        }

        match validate_external_http_url("http://127.0.0.1:3000/preview") {
            Ok(url) => assert_eq!(url.scheme(), "http"),
            Err(err) => panic!("expected localhost http URL to be accepted: {err}"),
        }

        assert!(validate_external_http_url("file:///System/Applications/Terminal.app").is_err());
        assert!(validate_external_http_url("javascript:alert(1)").is_err());
        assert!(validate_external_http_url("mailto:test@example.com").is_err());
        assert!(validate_external_http_url("   ").is_err());
    }

    #[test]
    fn preview_navigation_allows_http_https_and_about_blank_only() {
        assert!(is_allowed_preview_navigation_url(&parse_test_url(
            "http://localhost:5173/dashboard?tab=1#top"
        )));
        assert!(is_allowed_preview_navigation_url(&parse_test_url(
            "http://127.0.0.1:3000/"
        )));
        assert!(is_allowed_preview_navigation_url(&parse_test_url(
            "https://example.com/path"
        )));
        assert!(is_allowed_preview_navigation_url(&parse_test_url(
            "about:blank"
        )));

        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "file:///etc/passwd"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "javascript:alert(1)"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "data:text/html,<h1>x</h1>"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "tauri://localhost/index.html"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "kingscode://open"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "ipc://localhost/get_daemon_bootstrap"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "about:srcdoc"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "about:blank?x=1"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "blob:https://example.com/123"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "mailto:user@example.com"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "https://kingscode-pick.invalid/#%7B%7D"
        )));
        assert!(!is_allowed_preview_navigation_url(&parse_test_url(
            "http://kingscode-pick.invalid/"
        )));
        assert!(super::is_preview_pick_sentinel_url(&parse_test_url(
            "https://kingscode-pick.invalid/#%7B%7D"
        )));
        assert!(!super::is_preview_pick_sentinel_url(&parse_test_url(
            "http://kingscode-pick.invalid/#%7B%7D"
        )));
        assert!(!super::is_preview_pick_sentinel_url(&parse_test_url(
            "https://example.com/#%7B%7D"
        )));
    }

    #[test]
    fn validate_preview_url_rejects_disallowed_and_empty_inputs() {
        match validate_preview_url("  https://example.com/hello  ") {
            Ok(url) => assert_eq!(url.as_str(), "https://example.com/hello"),
            Err(err) => panic!("expected valid preview https URL: {err}"),
        }
        match validate_preview_url("about:blank") {
            Ok(url) => assert_eq!(url.as_str(), "about:blank"),
            Err(err) => panic!("expected about:blank to be valid: {err}"),
        }
        assert!(validate_preview_url("").is_err());
        assert!(validate_preview_url("   ").is_err());
        assert!(validate_preview_url("FILE:///etc/hosts").is_err());
        assert!(validate_preview_url("JAVASCRIPT:void(0)").is_err());
        assert!(validate_preview_url("DATA:text/plain,hi").is_err());
        assert!(validate_preview_url("tauri://localhost").is_err());
        assert!(validate_preview_url("kingscode://thread/1").is_err());
        assert!(validate_preview_url("not a url").is_err());
    }
}
