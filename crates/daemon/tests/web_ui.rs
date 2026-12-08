//! Integration tests for the daemon-served web UI: static files, SPA fallback, path safety,
//! caching, security headers, same-origin allowlisting, and browser-session cookie attributes.

use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::Response;
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

const INDEX_MARKER: &str = "web-ui-index-marker";
const INDEX_HTML: &str = "<!doctype html><html><head><title>KingsCode Test</title></head>\
<body><div id=\"root\">web-ui-index-marker</div>\
<script type=\"module\" src=\"/assets/app.js\"></script></body></html>";
const APP_JS: &str = "console.log('web ui');";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn some_or_panic<T>(opt: Option<T>, ctx: &str) -> T {
    match opt {
        Some(val) => val,
        None => panic!("{ctx}: unexpected None"),
    }
}

/// Creates a `web_dir` shaped like `apps/web/dist` and returns its owning tempdir.
fn write_test_web_dir() -> (tempfile::TempDir, PathBuf) {
    let guard = ok_or_panic(tempfile::tempdir(), "web tempdir");
    let web_dir = guard.path().join("web");
    ok_or_panic(
        std::fs::create_dir_all(web_dir.join("assets")),
        "create web dirs",
    );
    ok_or_panic(
        std::fs::write(web_dir.join("index.html"), INDEX_HTML),
        "write index.html",
    );
    ok_or_panic(
        std::fs::write(web_dir.join("assets").join("app.js"), APP_JS),
        "write app.js",
    );
    (guard, web_dir)
}

async fn start_test_daemon(web_dir: Option<PathBuf>) -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let mut cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    cfg.web_dir = web_dir;
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    (data_dir, handle)
}

fn build_req(
    method: Method,
    uri: &str,
    host: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host);
    if let Some(origin_val) = origin {
        builder = builder.header(header::ORIGIN, origin_val);
    }
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let payload = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            ok_or_panic(serde_json::to_vec(&value), "serialize json body")
        }
        None => Vec::new(),
    };
    ok_or_panic(builder.body(Body::from(payload)), "build request")
}

async fn send(
    app: &Router,
    method: Method,
    uri: &str,
    host: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Response {
    let request = build_req(method, uri, host, origin, bearer, body);
    ok_or_panic(app.clone().oneshot(request).await, "send request")
}

async fn text_of(response: Response) -> String {
    let bytes = ok_or_panic(to_bytes(response.into_body(), 1 << 20).await, "read body");
    String::from_utf8_lossy(&bytes).into_owned()
}

fn header_str(headers: &HeaderMap, name: axum::http::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

#[tokio::test]
async fn serves_index_and_spa_fallback_with_security_headers() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    for uri in ["/", "/pair", "/settings/general", "/env_1/thread_2"] {
        let response = send(&app, Method::GET, uri, &host, None, None, None).await;
        assert_eq!(response.status(), StatusCode::OK, "uri {uri}");
        let headers = response.headers().clone();
        assert_eq!(
            header_str(&headers, header::CONTENT_TYPE),
            Some("text/html; charset=utf-8"),
            "uri {uri}"
        );
        assert_eq!(
            header_str(&headers, header::CACHE_CONTROL),
            Some("no-cache"),
            "uri {uri}"
        );
        assert_eq!(
            header_str(&headers, header::X_CONTENT_TYPE_OPTIONS),
            Some("nosniff")
        );
        assert_eq!(
            header_str(&headers, header::REFERRER_POLICY),
            Some("no-referrer")
        );
        assert_eq!(header_str(&headers, header::X_FRAME_OPTIONS), Some("DENY"));
        let csp = some_or_panic(
            header_str(&headers, header::CONTENT_SECURITY_POLICY),
            "CSP header",
        );
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("script-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("object-src 'none'"));
        let body = text_of(response).await;
        assert!(body.contains(INDEX_MARKER), "uri {uri}");
    }

    // HEAD mirrors GET headers with no body.
    let head = send(&app, Method::HEAD, "/", &host, None, None, None).await;
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(
        header_str(head.headers(), header::CONTENT_TYPE),
        Some("text/html; charset=utf-8")
    );
    assert!(text_of(head).await.is_empty());

    handle.shutdown().await;
}

#[tokio::test]
async fn serves_assets_with_immutable_cache_and_missing_asset_is_404() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    let asset = send(&app, Method::GET, "/assets/app.js", &host, None, None, None).await;
    assert_eq!(asset.status(), StatusCode::OK);
    let content_type = some_or_panic(
        header_str(asset.headers(), header::CONTENT_TYPE),
        "asset content type",
    );
    assert!(
        content_type.contains("javascript"),
        "content type {content_type}"
    );
    assert_eq!(
        header_str(asset.headers(), header::CACHE_CONTROL),
        Some("public, max-age=31536000, immutable")
    );
    assert_eq!(
        header_str(asset.headers(), header::X_CONTENT_TYPE_OPTIONS),
        Some("nosniff")
    );
    assert!(
        !asset
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY)
    );
    assert_eq!(text_of(asset).await, APP_JS);

    // A missing asset (extension present) is a real 404, never the app shell.
    for uri in ["/assets/missing.js", "/favicon.ico", "/assets/app.css"] {
        let missing = send(&app, Method::GET, uri, &host, None, None, None).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "uri {uri}");
        let body = text_of(missing).await;
        assert!(!body.contains(INDEX_MARKER), "uri {uri}");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn rejects_path_traversal_and_never_serves_outside_web_dir() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    for uri in [
        "/../Cargo.toml",
        "/%2e%2e/Cargo.toml",
        "/%2E%2E/%2E%2E/etc/passwd",
        "/assets/%2e%2e/Cargo.toml",
        "/%2e%2e%2fCargo.toml",
        "/foo%00bar",
        "/foo%5cbar",
    ] {
        let response = send(&app, Method::GET, uri, &host, None, None, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "uri {uri}");
        let body = text_of(response).await;
        assert!(!body.contains(INDEX_MARKER), "uri {uri}");
        assert!(!body.contains("[workspace]"), "uri {uri}");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn reserved_prefixes_are_not_the_spa_and_non_get_methods_are_not_served() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    // `/api/*` keeps its existing 404 and never falls back to index.html.
    let api = send(
        &app,
        Method::GET,
        "/api/does-not-exist",
        &host,
        None,
        None,
        None,
    )
    .await;
    assert_eq!(api.status(), StatusCode::NOT_FOUND);
    assert!(!text_of(api).await.contains(INDEX_MARKER));

    // Other reserved prefixes never become client routes either.
    for uri in [
        "/ws-unknown",
        "/hooks/nope",
        "/oauth/nope",
        "/.well-known/nope",
    ] {
        let response = send(&app, Method::GET, uri, &host, None, None, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "uri {uri}");
        assert!(!text_of(response).await.contains(INDEX_MARKER), "uri {uri}");
    }

    // Static serving is GET/HEAD only.
    for (method, uri) in [
        (Method::POST, "/"),
        (Method::PUT, "/pair"),
        (Method::DELETE, "/assets/app.js"),
    ] {
        let response = send(&app, method.clone(), uri, &host, None, None, None).await;
        assert_eq!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {uri}"
        );
        assert_eq!(
            header_str(response.headers(), header::ALLOW),
            Some("GET, HEAD")
        );
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn without_web_dir_root_is_not_the_spa() {
    let (_data_dir, handle) = start_test_daemon(None).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();

    for uri in ["/", "/pair"] {
        let response = send(&app, Method::GET, uri, &host, None, None, None).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "uri {uri}");
        assert!(!text_of(response).await.contains(INDEX_MARKER), "uri {uri}");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn web_ui_enables_loopback_self_origins_only_when_serving() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let port = state.port;

    for origin in [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
    ] {
        let response = send(&app, Method::GET, "/", &host, Some(&origin), None, None).await;
        assert_eq!(response.status(), StatusCode::OK, "origin {origin}");
        assert_eq!(
            header_str(response.headers(), header::ACCESS_CONTROL_ALLOW_ORIGIN),
            Some(origin.as_str()),
            "origin {origin}"
        );
    }

    handle.shutdown().await;

    // With no web UI the daemon's own loopback origin is not a trusted browser origin.
    let (_data_dir, handle) = start_test_daemon(None).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let origin = format!("http://127.0.0.1:{}", state.port);
    let response = send(
        &app,
        Method::GET,
        "/api/health",
        &host,
        Some(&origin),
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    handle.shutdown().await;
}

async fn create_pairing_code(app: &Router, host: &str, origin: &str, owner: &str) -> String {
    let response = send(
        app,
        Method::POST,
        "/api/auth/pairing-token",
        host,
        Some(origin),
        Some(owner),
        Some(json!({
            "label": "Browser Client",
            "scopes": ["orchestration:read"],
        })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "pairing token");
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 1 << 20).await,
        "read pairing body",
    );
    let value: Value = ok_or_panic(serde_json::from_slice(&bytes), "parse pairing body");
    some_or_panic(
        value.get("credential").and_then(Value::as_str),
        "credential",
    )
    .to_string()
}

async fn browser_session_cookie(app: &Router, host: &str, origin: &str, code: &str) -> String {
    let response = send(
        app,
        Method::POST,
        "/api/auth/browser-session",
        host,
        Some(origin),
        None,
        Some(json!({ "credential": code })),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "browser session");
    some_or_panic(
        header_str(response.headers(), header::SET_COOKIE),
        "Set-Cookie header",
    )
    .to_string()
}

#[tokio::test]
async fn browser_session_cookie_is_strict_and_secure_only_over_https() {
    let (_web_guard, web_dir) = write_test_web_dir();
    let (_data_dir, handle) = start_test_daemon(Some(web_dir)).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let host = state.expected_host.clone();
    let owner = state.token.as_str().to_string();
    let http_origin = format!("http://127.0.0.1:{}", state.port);

    // Plain-http LAN/localhost: SameSite=Strict, HttpOnly, Path=/, and no Secure (browsers drop
    // Secure cookies set over plain HTTP on non-localhost hosts).
    let http_code = create_pairing_code(&app, &host, &http_origin, &owner).await;
    let http_cookie = browser_session_cookie(&app, &host, &http_origin, &http_code).await;
    assert!(http_cookie.starts_with("kingscode_session="));
    assert!(http_cookie.contains("HttpOnly"));
    assert!(http_cookie.contains("SameSite=Strict"));
    assert!(http_cookie.contains("Path=/"));
    assert!(!http_cookie.contains("; Secure"), "cookie {http_cookie}");

    // An HTTPS page origin (Tailscale Serve / reverse proxy) gets Secure.
    let https_origin = "https://tauri.localhost";
    let https_code = create_pairing_code(&app, &host, https_origin, &owner).await;
    let https_cookie = browser_session_cookie(&app, &host, https_origin, &https_code).await;
    assert!(https_cookie.contains("SameSite=Strict"));
    assert!(https_cookie.contains("; Secure"), "cookie {https_cookie}");

    handle.shutdown().await;
}
