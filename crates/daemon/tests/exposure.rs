//! Integration tests for network exposure modes (`local-only`, `lan`, Tailscale Serve,
//! and `remote-reachable`) enforced by `host_and_origin_guard` and `exposure.*` RPC dispatch.

use std::fmt::Debug;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use kingscode_daemon::exposure::{
    DEFAULT_LAN_PORT, DEFAULT_TAILSCALE_HTTPS_PORT, ExposureMode, ExposurePolicy,
    dispatch as dispatch_exposure,
};
use kingscode_daemon::{DaemonConfig, DaemonHandle, MachineKind, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;
use tracing::instrument::WithSubscriber;
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

struct LocalOnlyStartupObserver;

impl Subscriber for LocalOnlyStartupObserver {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_event()
            && matches!(
                metadata.name(),
                "lan_listener_bound" | "tailscale_serve_restore"
            )
    }

    fn event(&self, event: &Event<'_>) {
        if self.enabled(event.metadata()) {
            panic!(
                "unexpected exposure during startup: {}",
                event.metadata().name()
            );
        }
    }

    fn new_span(&self, _attributes: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}
}

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

async fn start_test_daemon(
    public_hosts: Vec<String>,
) -> (tempfile::TempDir, std::sync::Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let mut cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    cfg.public_hosts = public_hosts;
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    (data_dir, handle)
}

#[tokio::test]
async fn local_only_startup_override_skips_saved_lan_and_tailscale() {
    let (data_dir, first_launch) = start_test_daemon(Vec::new()).await;
    let lan_port_reservation =
        ok_or_panic(TcpListener::bind("0.0.0.0:0").await, "reserve LAN port");
    let lan_port = ok_or_panic(lan_port_reservation.local_addr(), "LAN address").port();
    let store = &first_launch.state().store;
    ok_or_panic(
        store
            .update_environment_exposure_mode("lan", "0.0.0.0", lan_port)
            .await,
        "save LAN mode",
    );
    ok_or_panic(
        store.update_environment_tailscale_serve(true).await,
        "save Tailscale Serve preference",
    );
    first_launch.shutdown().await;

    let loopback = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind loopback");
    let mut config = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    config.exposure_override = Some(ExposureMode::LocalOnly);
    drop(lan_port_reservation);
    let handle = ok_or_panic(
        DaemonHandle::start(loopback, config)
            .with_subscriber(LocalOnlyStartupObserver)
            .await,
        "start override",
    );

    let policy = handle.state().exposure.policy();
    assert_eq!(policy.mode, ExposureMode::LocalOnly);
    assert!(policy.lan_addresses.is_empty());
    assert!(!policy.tailscale_serve_enabled);
    assert!(policy.tailscale_dns_name.is_none());
    let _lan_port_available = ok_or_panic(
        TcpListener::bind(("0.0.0.0", lan_port)).await,
        "LAN port remains unbound",
    );
    let saved = ok_or_panic(
        handle
            .state()
            .store
            .load_or_create_environment_meta("test", MachineKind::Desktop)
            .await,
        "read saved exposure",
    );
    assert_eq!(saved.exposure_mode, "local-only");
    assert!(saved.tailscale_serve_enabled);

    handle.shutdown().await;
}

fn build_req(
    method: Method,
    uri: &str,
    host: &str,
    origin: Option<&str>,
    bearer: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host);
    if let Some(origin_val) = origin {
        builder = builder.header(header::ORIGIN, origin_val);
    }
    if let Some(auth_val) = bearer {
        builder = builder.header(header::AUTHORIZATION, auth_val);
    }
    ok_or_panic(builder.body(Body::empty()), "build request")
}

#[tokio::test]
async fn local_only_mode_host_origin_mcp_and_missing_origin_policy() {
    let (_data_dir, handle) = start_test_daemon(Vec::new()).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let port = state.port;
    let bearer = format!("Bearer {}", state.token.as_str());

    // Loopback hosts are always allowed with an allowlisted origin + credentials.
    for host in [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            &host,
            Some("tauri://localhost"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "loopback health");
        assert_eq!(res.status(), StatusCode::OK, "host {host}");
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("tauri://localhost")
        );
    }

    // Non-loopback hosts are rejected in local-only mode. A different port on a loopback
    // literal is now allowed (SSH `-L` forwards), but a different 127.x address is not.
    for bad_host in ["192.168.1.42:3773", "evil.example", "127.0.0.2:3773"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            bad_host,
            Some("tauri://localhost"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "bad host");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "host {bad_host}");
    }

    // Disallowed and null/wildcard origins are rejected.
    let expected_host = state.expected_host.clone();
    for bad_origin in [
        "null",
        "*",
        "https://evil.example",
        "http://192.168.1.42:3773",
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            &expected_host,
            Some(bad_origin),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "bad origin");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "origin {bad_origin}");
    }

    // `/mcp` rejects ANY Origin header even when allowlisted.
    let mcp_req = build_req(
        Method::POST,
        "/mcp",
        &expected_host,
        Some("tauri://localhost"),
        Some(&bearer),
    );
    let mcp_res = ok_or_panic(app.clone().oneshot(mcp_req).await, "mcp with origin");
    assert_eq!(mcp_res.status(), StatusCode::FORBIDDEN);

    // Missing Origin passes host_and_origin_guard without CORS headers and reaches auth (401).
    let no_origin_unauth = build_req(Method::GET, "/api/health", &expected_host, None, None);
    let unauth_res = ok_or_panic(
        app.clone().oneshot(no_origin_unauth).await,
        "missing origin unauth",
    );
    assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        unauth_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    // Missing Origin with valid Bearer succeeds without CORS headers.
    let no_origin_authed = build_req(
        Method::GET,
        "/api/health",
        &expected_host,
        None,
        Some(&bearer),
    );
    let authed_res = ok_or_panic(app.oneshot(no_origin_authed).await, "missing origin authed");
    assert_eq!(authed_res.status(), StatusCode::OK);
    assert!(
        authed_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn forwarded_loopback_host_on_another_port_is_allowed_but_foreign_hosts_are_rejected() {
    let (_data_dir, handle) = start_test_daemon(Vec::new()).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());

    // An SSH `-L 127.0.0.1:<local_port>:127.0.0.1:<daemon_port>` forward presents a loopback
    // host on a different local port; the environment descriptor must still be served.
    for host in [
        "127.0.0.1:8080",
        "127.0.0.1:1",
        "localhost:8080",
        "[::1]:8080",
        "127.0.0.1",
        "localhost",
    ] {
        let req = build_req(
            Method::GET,
            "/.well-known/t3/environment",
            host,
            Some("tauri://localhost"),
            None,
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "forwarded loopback host");
        assert_eq!(res.status(), StatusCode::OK, "host {host}");
    }

    // Rebinding-style and malformed hosts are still rejected.
    for host in [
        "evil.example:443",
        "127.0.0.2:8080",
        "127.0.0.1.evil.com:80",
        "localhost.:80",
        "localhost:0",
    ] {
        let req = build_req(
            Method::GET,
            "/.well-known/t3/environment",
            host,
            Some("tauri://localhost"),
            None,
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "foreign host");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "host {host}");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn lan_mode_allows_lan_host_and_origin_and_enforces_null_mcp_and_auth() {
    let (_data_dir, handle) = start_test_daemon(Vec::new()).await;
    let state = handle.state().clone();
    state.exposure.set_policy_for_tests(ExposurePolicy {
        mode: ExposureMode::Lan,
        tailscale_serve_enabled: false,
        tailscale_https_port: DEFAULT_TAILSCALE_HTTPS_PORT,
        tailscale_dns_name: None,
        lan_addresses: vec!["192.168.1.42".to_string()],
        local_hostname: Some("Studio-Mac".to_string()),
        public_hosts: Vec::new(),
        user_allowed_origins: Vec::new(),
        listen_addr: state.listen_addr,
        lan_port: DEFAULT_LAN_PORT,
    });
    let app = build_router(state.clone());
    let bearer = format!("Bearer {}", state.token.as_str());

    // Allowed LAN IP and mDNS hosts + same-origin HTTP origins.
    for (host, origin) in [
        ("192.168.1.42:3773", "http://192.168.1.42:3773"),
        ("studio-mac.local:3773", "http://studio-mac.local:3773"),
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            host,
            Some(origin),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "lan health");
        assert_eq!(res.status(), StatusCode::OK, "host {host}");
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some(origin)
        );
    }

    // Denied hosts and origins in LAN mode.
    for bad_host in ["192.168.1.99:3773", "192.168.1.42:9999", "evil.example"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            bad_host,
            Some("http://192.168.1.42:3773"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "lan bad host");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "host {bad_host}");
    }
    for bad_origin in [
        "null",
        "*",
        "https://evil.example",
        "https://192.168.1.42:3773",
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            "192.168.1.42:3773",
            Some(bad_origin),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "lan bad origin");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "origin {bad_origin}");
    }

    // `/mcp` with a LAN Origin is still 403.
    let mcp_req = build_req(
        Method::POST,
        "/mcp",
        "192.168.1.42:3773",
        Some("http://192.168.1.42:3773"),
        Some(&bearer),
    );
    let mcp_res = ok_or_panic(app.clone().oneshot(mcp_req).await, "lan mcp");
    assert_eq!(mcp_res.status(), StatusCode::FORBIDDEN);

    // Missing Origin reaches auth -> 401 without credentials, no CORS headers.
    let no_origin = build_req(Method::GET, "/api/health", "192.168.1.42:3773", None, None);
    let unauth_res = ok_or_panic(app.oneshot(no_origin).await, "lan missing origin");
    assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        unauth_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn tailscale_enabled_allows_magicdns_host_and_origin_and_enforces_null_mcp_and_auth() {
    let (_data_dir, handle) = start_test_daemon(Vec::new()).await;
    let state = handle.state().clone();
    state.exposure.set_policy_for_tests(ExposurePolicy {
        mode: ExposureMode::LocalOnly,
        tailscale_serve_enabled: true,
        tailscale_https_port: 443,
        tailscale_dns_name: Some("devbox.tail9999.ts.net".to_string()),
        lan_addresses: Vec::new(),
        local_hostname: Some("devbox".to_string()),
        public_hosts: Vec::new(),
        user_allowed_origins: Vec::new(),
        listen_addr: state.listen_addr,
        lan_port: DEFAULT_LAN_PORT,
    });
    let app = build_router(state.clone());
    let bearer = format!("Bearer {}", state.token.as_str());

    for host in ["devbox.tail9999.ts.net", "DEVBOX.TAIL9999.TS.NET:443"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            host,
            Some("https://devbox.tail9999.ts.net"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "tailscale health");
        assert_eq!(res.status(), StatusCode::OK, "host {host}");
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("https://devbox.tail9999.ts.net")
        );
    }

    for bad_host in ["other.tail9999.ts.net", "devbox.tail9999.ts.net:8443"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            bad_host,
            Some("https://devbox.tail9999.ts.net"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "tailscale bad host");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "host {bad_host}");
    }

    for bad_origin in [
        "null",
        "*",
        "http://devbox.tail9999.ts.net",
        "https://evil.example",
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            "devbox.tail9999.ts.net",
            Some(bad_origin),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "tailscale bad origin");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "origin {bad_origin}");
    }

    let mcp_req = build_req(
        Method::POST,
        "/mcp",
        "devbox.tail9999.ts.net",
        Some("https://devbox.tail9999.ts.net"),
        Some(&bearer),
    );
    let mcp_res = ok_or_panic(app.clone().oneshot(mcp_req).await, "tailscale mcp");
    assert_eq!(mcp_res.status(), StatusCode::FORBIDDEN);

    let no_origin = build_req(
        Method::GET,
        "/api/health",
        "devbox.tail9999.ts.net",
        None,
        None,
    );
    let unauth_res = ok_or_panic(app.oneshot(no_origin).await, "tailscale missing origin");
    assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        unauth_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn remote_reachable_mode_allows_public_host_and_origin_and_enforces_null_mcp_and_auth() {
    let (_data_dir, handle) = start_test_daemon(vec!["code.example.com".to_string()]).await;
    let state = handle.state().clone();
    let app = build_router(state.clone());
    let bearer = format!("Bearer {}", state.token.as_str());

    for host in [
        "code.example.com",
        "CODE.EXAMPLE.COM:443",
        "code.example.com:8443",
    ] {
        let req = build_req(
            Method::GET,
            "/api/health",
            host,
            Some("https://code.example.com"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "public host health");
        assert_eq!(res.status(), StatusCode::OK, "host {host}");
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("https://code.example.com")
        );
    }

    for bad_host in ["evil.code.example.com", "evil.example"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            bad_host,
            Some("https://code.example.com"),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "public bad host");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "host {bad_host}");
    }

    for bad_origin in ["null", "*", "https://evil.example"] {
        let req = build_req(
            Method::GET,
            "/api/health",
            "code.example.com",
            Some(bad_origin),
            Some(&bearer),
        );
        let res = ok_or_panic(app.clone().oneshot(req).await, "public bad origin");
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "origin {bad_origin}");
    }

    let mcp_req = build_req(
        Method::POST,
        "/mcp",
        "code.example.com",
        Some("https://code.example.com"),
        Some(&bearer),
    );
    let mcp_res = ok_or_panic(app.clone().oneshot(mcp_req).await, "public mcp");
    assert_eq!(mcp_res.status(), StatusCode::FORBIDDEN);

    let no_origin = build_req(Method::GET, "/api/health", "code.example.com", None, None);
    let unauth_res = ok_or_panic(app.oneshot(no_origin).await, "public missing origin");
    assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        unauth_res
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );

    handle.shutdown().await;
}

#[tokio::test]
async fn exposure_dispatch_reports_state_and_advertised_endpoints() {
    let (_data_dir, handle) = start_test_daemon(Vec::new()).await;
    let state = handle.state().clone();

    let local_state = ok_or_panic(
        dispatch_exposure(&state, "exposure.get_state", json!({})).await,
        "exposure.get_state local",
    );
    assert_eq!(
        local_state.get("mode").and_then(Value::as_str),
        Some("local-only")
    );
    assert_eq!(local_state.get("endpointUrl"), Some(&Value::Null));
    assert_eq!(
        local_state
            .get("tailscaleServeEnabled")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        local_state
            .get("tailscaleServePort")
            .and_then(Value::as_u64),
        Some(443)
    );

    state.exposure.set_policy_for_tests(ExposurePolicy {
        mode: ExposureMode::Lan,
        tailscale_serve_enabled: true,
        tailscale_https_port: 8443,
        tailscale_dns_name: Some("studio.tail1234.ts.net".to_string()),
        lan_addresses: vec!["192.168.1.42".to_string()],
        local_hostname: Some("studio".to_string()),
        public_hosts: Vec::new(),
        user_allowed_origins: Vec::new(),
        listen_addr: state.listen_addr,
        lan_port: DEFAULT_LAN_PORT,
    });

    let exposed_state = ok_or_panic(
        dispatch_exposure(&state, "exposure.get_state", json!({})).await,
        "exposure.get_state exposed",
    );
    assert_eq!(
        exposed_state.get("mode").and_then(Value::as_str),
        Some("network-accessible")
    );
    assert_eq!(
        exposed_state.get("endpointUrl").and_then(Value::as_str),
        Some("https://studio.tail1234.ts.net:8443")
    );
    assert_eq!(
        exposed_state.get("advertisedHost").and_then(Value::as_str),
        Some("studio.tail1234.ts.net:8443")
    );
    assert_eq!(
        exposed_state
            .get("tailscaleServeEnabled")
            .and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        exposed_state
            .get("tailscaleServePort")
            .and_then(Value::as_u64),
        Some(8443)
    );

    let endpoints_val = ok_or_panic(
        dispatch_exposure(&state, "exposure.advertised_endpoints", json!({})).await,
        "exposure.advertised_endpoints",
    );
    let endpoints = match endpoints_val.get("endpoints").and_then(Value::as_array) {
        Some(list) => list,
        None => panic!("expected endpoints array, got {endpoints_val:?}"),
    };
    assert_eq!(endpoints.len(), 3);
    assert_eq!(
        endpoints
            .first()
            .and_then(|e| e.get("reachability"))
            .and_then(Value::as_str),
        Some("loopback")
    );
    assert_eq!(
        endpoints
            .get(1)
            .and_then(|e| e.get("reachability"))
            .and_then(Value::as_str),
        Some("lan")
    );
    assert_eq!(
        endpoints
            .get(1)
            .and_then(|e| e.pointer("/compatibility/hostedHttpsApp"))
            .and_then(Value::as_str),
        Some("mixed-content-blocked")
    );
    assert_eq!(
        endpoints
            .get(2)
            .and_then(|e| e.get("reachability"))
            .and_then(Value::as_str),
        Some("private-network")
    );
    assert_eq!(
        endpoints
            .get(2)
            .and_then(|e| e.pointer("/compatibility/hostedHttpsApp"))
            .and_then(Value::as_str),
        Some("compatible")
    );

    handle.shutdown().await;
}
