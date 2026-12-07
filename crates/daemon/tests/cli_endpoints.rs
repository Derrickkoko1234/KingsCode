//! Integration tests for the CLI-backing HTTP endpoints:
//! `GET /api/auth/clients` and `GET /api/exposure/endpoints`.

use std::fmt::Debug;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use kingscode_daemon::auth::AuthContext;
use kingscode_daemon::auth_http::{CreatePairingTokenInput, create_pairing_token};
use kingscode_daemon::{DaemonConfig, DaemonHandle, build_router};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tower::ServiceExt;

const GRANT_TYPE_EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const TOKEN_TYPE_BOOTSTRAP: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
const TOKEN_TYPE_ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";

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

async fn start_test_daemon() -> (tempfile::TempDir, Arc<DaemonHandle>) {
    let data_dir = ok_or_panic(tempfile::tempdir(), "data tempdir");
    let listener = ok_or_panic(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let cfg = DaemonConfig::new(data_dir.path().to_path_buf(), "0.1.0-test");
    let handle = ok_or_panic(DaemonHandle::start(listener, cfg).await, "start daemon");
    (data_dir, handle)
}

fn loopback_peer() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 41_000)
}

/// Sends a CLI-style loopback HTTP request (explicit `Host`, optional `Bearer`, no `Origin`).
async fn send_cli_request(
    app: &axum::Router,
    host: &str,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, host);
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
    let mut request = ok_or_panic(builder.body(Body::from(payload)), "build request");
    request
        .extensions_mut()
        .insert(ConnectInfo(loopback_peer()));
    let response = ok_or_panic(app.clone().oneshot(request).await, "oneshot");
    let status = response.status();
    let bytes = ok_or_panic(
        to_bytes(response.into_body(), 1024 * 1024).await,
        "read body",
    );
    let json_body = if bytes.is_empty() {
        Value::Null
    } else {
        ok_or_panic(serde_json::from_slice(&bytes), "parse response json")
    };
    (status, json_body)
}

async fn pair_client_with_scopes(
    daemon: &Arc<DaemonHandle>,
    app: &axum::Router,
    host: &str,
    label: &str,
    scopes: &[&str],
) -> String {
    let created = ok_or_panic(
        create_pairing_token(
            daemon.state(),
            &AuthContext::owner(),
            CreatePairingTokenInput {
                label: Some(label.to_string()),
                scopes: Some(scopes.iter().map(|s| (*s).to_string()).collect()),
                access: None,
                purpose: None,
                ttl_ms: None,
            },
        )
        .await,
        "create pairing token",
    );
    let (status, exchanged) = send_cli_request(
        app,
        host,
        Method::POST,
        "/oauth/token",
        None,
        Some(json!({
            "grant_type": GRANT_TYPE_EXCHANGE,
            "subject_token": created.credential,
            "subject_token_type": TOKEN_TYPE_BOOTSTRAP,
            "requested_token_type": TOKEN_TYPE_ACCESS,
            "client_label": label,
            "client_device_type": "desktop",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "oauth exchange failed: {exchanged}");
    some_or_panic(
        exchanged.get("access_token").and_then(Value::as_str),
        "access_token",
    )
    .to_string()
}

#[tokio::test]
async fn auth_clients_endpoint_enforces_credentials_and_access_read_scope() {
    let (_dir, daemon) = start_test_daemon().await;
    let bootstrap = daemon.bootstrap();
    let host = format!("127.0.0.1:{}", daemon.state().port);
    let app = build_router(Arc::clone(daemon.state()));

    // Missing credential -> 401.
    let (status, body) =
        send_cli_request(&app, &host, Method::GET, "/api/auth/clients", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("auth_invalid")
    );
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some("missing_credential")
    );

    // Invalid bearer token -> 401.
    let (status, body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/clients",
        Some("not-a-valid-token"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some("invalid_credential")
    );

    let reader_token = pair_client_with_scopes(
        &daemon,
        &app,
        &host,
        "Access Reader",
        &["orchestration:read", "access:read"],
    )
    .await;
    let limited_token = pair_client_with_scopes(
        &daemon,
        &app,
        &host,
        "Read Only Orchestration",
        &["orchestration:read"],
    )
    .await;

    // Per-launch token (Principal::Owner) -> 200 with both paired clients.
    let (status, owner_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/clients",
        Some(&bootstrap.token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let owner_sessions = some_or_panic(
        owner_body.get("clientSessions").and_then(Value::as_array),
        "clientSessions array",
    );
    assert_eq!(owner_sessions.len(), 2);
    assert!(
        owner_sessions
            .iter()
            .all(|s| s.get("current").and_then(Value::as_bool) == Some(false))
    );
    assert!(owner_sessions.iter().any(|s| {
        s.get("client")
            .and_then(|c| c.get("label"))
            .and_then(Value::as_str)
            == Some("Access Reader")
    }));
    assert!(owner_sessions.iter().any(|s| {
        s.get("client")
            .and_then(|c| c.get("label"))
            .and_then(Value::as_str)
            == Some("Read Only Orchestration")
    }));

    // Client holding `access:read` -> 200 and marks its own session `current: true`.
    let (status, reader_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/clients",
        Some(&reader_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reader_sessions = some_or_panic(
        reader_body.get("clientSessions").and_then(Value::as_array),
        "reader clientSessions array",
    );
    assert_eq!(reader_sessions.len(), 2);
    assert_eq!(
        reader_sessions
            .iter()
            .filter(|s| s.get("current").and_then(Value::as_bool) == Some(true))
            .count(),
        1
    );

    // Client lacking `access:read` -> 403 insufficient_scope.
    let (status, forbidden_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/clients",
        Some(&limited_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        forbidden_body.get("_tag").and_then(Value::as_str),
        Some("EnvironmentScopeRequiredError")
    );
    assert_eq!(
        forbidden_body.get("code").and_then(Value::as_str),
        Some("insufficient_scope")
    );
    assert_eq!(
        forbidden_body
            .get("requiredPermission")
            .and_then(Value::as_str),
        Some("access:read")
    );

    // Launch token calling revoke-others revokes every paired client.
    let (status, revoke_body) = send_cli_request(
        &app,
        &host,
        Method::POST,
        "/api/auth/clients/revoke-others",
        Some(&bootstrap.token),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        revoke_body.get("revokedCount").and_then(Value::as_u64),
        Some(2)
    );

    let (status, after_revoke) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/auth/clients",
        Some(&bootstrap.token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let remaining = some_or_panic(
        after_revoke.get("clientSessions").and_then(Value::as_array),
        "remaining clientSessions",
    );
    assert!(remaining.is_empty());

    daemon.shutdown().await;
}

#[tokio::test]
async fn exposure_endpoints_enforces_credentials_and_access_read_scope() {
    let (_dir, daemon) = start_test_daemon().await;
    let bootstrap = daemon.bootstrap();
    let host = format!("127.0.0.1:{}", daemon.state().port);
    let app = build_router(Arc::clone(daemon.state()));

    // Missing credential -> 401.
    let (status, body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/exposure/endpoints",
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body.get("code").and_then(Value::as_str),
        Some("auth_invalid")
    );
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some("missing_credential")
    );

    // Invalid bearer token -> 401.
    let (status, body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/exposure/endpoints",
        Some("bad-token"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        body.get("reason").and_then(Value::as_str),
        Some("invalid_credential")
    );

    // Per-launch token -> 200 with available loopback endpoint matching daemon port.
    let (status, owner_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/exposure/endpoints",
        Some(&bootstrap.token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let owner_endpoints = some_or_panic(
        owner_body.get("endpoints").and_then(Value::as_array),
        "endpoints array",
    );
    assert!(owner_endpoints.iter().any(|endpoint| {
        endpoint.get("reachability").and_then(Value::as_str) == Some("loopback")
            && endpoint.get("status").and_then(Value::as_str) == Some("available")
            && endpoint.get("httpBaseUrl").and_then(Value::as_str)
                == Some(bootstrap.http_url.as_str())
    }));

    // Client with `access:read` -> 200.
    let reader_token =
        pair_client_with_scopes(&daemon, &app, &host, "Endpoint Reader", &["access:read"]).await;
    let (status, reader_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/exposure/endpoints",
        Some(&reader_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reader_endpoints = some_or_panic(
        reader_body.get("endpoints").and_then(Value::as_array),
        "reader endpoints array",
    );
    assert!(!reader_endpoints.is_empty());

    // Client without `access:read` -> 403 insufficient_scope.
    let limited_token = pair_client_with_scopes(
        &daemon,
        &app,
        &host,
        "No Access Read",
        &["orchestration:read"],
    )
    .await;
    let (status, forbidden_body) = send_cli_request(
        &app,
        &host,
        Method::GET,
        "/api/exposure/endpoints",
        Some(&limited_token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        forbidden_body.get("_tag").and_then(Value::as_str),
        Some("EnvironmentScopeRequiredError")
    );
    assert_eq!(
        forbidden_body.get("code").and_then(Value::as_str),
        Some("insufficient_scope")
    );
    assert_eq!(
        forbidden_body
            .get("requiredPermission")
            .and_then(Value::as_str),
        Some("access:read")
    );

    daemon.shutdown().await;
}
