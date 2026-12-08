//! Cross-instance acceptance through two separate daemon databases and real HTTP/WS sockets.

use std::fmt::Debug;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::{
    ClientFrame, DaemonBootstrap, ProjectAddParams, RpcError, RuntimeMode, ServerFrame, Thread,
    ThreadCreateParams, TurnStatus, WorkspaceMode,
};
use kingscode_test_fixtures::fake_acp_agent_bin_path;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const DEADLINE: Duration = Duration::from_secs(15);
const REVOKE_DEADLINE: Duration = Duration::from_secs(2);

fn ok<T, E: Debug>(result: Result<T, E>, context: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{context}: {error:?}"),
    }
}

async fn within<T>(deadline: Duration, future: impl Future<Output = T>, context: &str) -> T {
    ok(timeout(deadline, future).await, context)
}

fn some<T>(value: Option<T>, context: &str) -> T {
    match value {
        Some(value) => value,
        None => panic!("{context}: unexpected None"),
    }
}

fn string<'a>(value: &'a Value, pointer: &str) -> &'a str {
    some(value.pointer(pointer).and_then(Value::as_str), pointer)
}

struct Daemon {
    data_dir: tempfile::TempDir,
    handle: std::sync::Arc<DaemonHandle>,
    bootstrap: DaemonBootstrap,
    origin: String,
}

impl Daemon {
    async fn start(label: &str) -> Self {
        let dir = ok(tempfile::tempdir(), "create temp directory");
        let listener = ok(TcpListener::bind("127.0.0.1:0").await, "bind listener");
        let addr = ok(listener.local_addr(), "listener address");
        let mut config = DaemonConfig::new(dir.path().to_path_buf(), "0.1.0-test");
        config.label = Some(label.to_string());
        let handle = ok(DaemonHandle::start(listener, config).await, "start daemon");
        let bootstrap = handle.bootstrap();
        Self {
            data_dir: dir,
            handle,
            bootstrap,
            origin: format!("http://{addr}"),
        }
    }

    async fn add_project(&self, path: &Path, name: &str) -> String {
        ok(
            self.handle
                .state()
                .store
                .add_project(ProjectAddParams {
                    id: None,
                    root_path: path.to_string_lossy().into_owned(),
                    name: Some(name.to_string()),
                    setup_script: None,
                })
                .await,
            "add project",
        )
        .id
    }

    async fn add_thread(&self, project_id: &str) -> Thread {
        ok(
            self.handle
                .state()
                .store
                .create_thread(
                    ThreadCreateParams {
                        id: None,
                        project_id: project_id.to_string(),
                        title: Some("Existing thread".to_string()),
                        provider: None,
                        provider_agent_id: Some("opencode".to_string()),
                        model: None,
                        workspace_mode: None,
                        runtime_mode: Some(RuntimeMode::FullAccess),
                        interaction_mode: None,
                        branch: None,
                        base_ref: None,
                        worktree_path: None,
                        start_from_origin: None,
                        initial_message: None,
                        worktree_submodules: None,
                    },
                    "opencode",
                )
                .await,
            "create local thread",
        )
    }

    fn post(&self, client: &Client, path: &str, token: &str, value: Value) -> RequestBuilder {
        client
            .post(format!("{}{}", self.origin, path))
            .bearer_auth(token)
            .header(header::CONTENT_TYPE, "application/json")
            .timeout(DEADLINE)
            .body(value.to_string())
    }

    async fn owner_post(&self, client: &Client, path: &str, value: Value) -> Value {
        let response = ok(
            self.post(client, path, &self.bootstrap.token, value)
                .send()
                .await,
            "owner POST",
        );
        assert!(
            response.status().is_success(),
            "{path} returned {}",
            response.status()
        );
        json_body(response).await
    }

    fn mcp(&self, client: &Client, token: &str, method: &str, params: Value) -> RequestBuilder {
        self.post(
            client,
            "/mcp",
            token,
            json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
        )
    }

    async fn tool(&self, client: &Client, token: &str, name: &str, arguments: Value) -> ToolReply {
        let request = self.mcp(
            client,
            token,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        );
        let response = ok(request.send().await, "MCP tool HTTP");
        assert_eq!(response.status(), StatusCode::OK);
        let body = json_body(response).await;
        if body.get("error").is_some() {
            return ToolReply::Unavailable;
        }
        let text = string(&body, "/result/content/0/text");
        match body.pointer("/result/isError").and_then(Value::as_bool) {
            Some(true) => ToolReply::Failed(text.to_string()),
            Some(false) => ToolReply::Success(ok(serde_json::from_str(text), "parse tool result")),
            None => panic!("missing isError"),
        }
    }

    fn thread_route(
        &self,
        client: &Client,
        route: &str,
        thread: &str,
        extra: &str,
        bearer: &str,
    ) -> RequestBuilder {
        client
            .get(format!(
                "{}/api/links/thread/{route}?threadId={thread}{extra}",
                self.origin
            ))
            .bearer_auth(bearer)
    }

    async fn completed_turns(&self, thread: &str, count: usize) {
        within(
            DEADLINE,
            async {
                loop {
                    let turns = ok(
                        self.handle.state().store.list_turns(thread).await,
                        "read peer turns",
                    );
                    if turns
                        .iter()
                        .filter(|turn| turn.status == TurnStatus::Completed)
                        .count()
                        >= count
                    {
                        break;
                    }
                    sleep(Duration::from_millis(30)).await;
                }
            },
            "fake ACP turns did not complete",
        )
        .await;
    }
}

enum ToolReply {
    Success(Value),
    Failed(String),
    Unavailable,
}

impl ToolReply {
    fn success(self) -> Value {
        match self {
            Self::Success(value) => value,
            Self::Failed(message) => panic!("tool failed: {message}"),
            Self::Unavailable => panic!("tool unavailable"),
        }
    }

    fn failure(self) -> String {
        match self {
            Self::Failed(message) => message,
            Self::Success(_) => panic!("expected a tool error"),
            Self::Unavailable => panic!("expected an available tool with an application error"),
        }
    }
}

async fn json_body(response: Response) -> Value {
    let body = ok(response.bytes().await, "read JSON body");
    ok(serde_json::from_slice(&body), "parse response JSON")
}

const PEER_DESCRIPTOR_PATH: &str = "/.well-known/t3/environment";

struct AlternateOrigin {
    url: String,
    served_descriptor: Arc<AtomicBool>,
    relayed_success: Arc<AtomicBool>,
    saw_authorization: Arc<AtomicBool>,
    task: tokio::task::JoinHandle<()>,
}

impl AlternateOrigin {
    async fn start(descriptor: Value, upstream: Option<(Client, String)>) -> Self {
        let listener = ok(
            TcpListener::bind("127.0.0.1:0").await,
            "bind alternate origin",
        );
        let url = format!(
            "http://{}",
            ok(listener.local_addr(), "alternate origin address")
        );
        let served_descriptor = Arc::new(AtomicBool::new(false));
        let relayed_success = Arc::new(AtomicBool::new(false));
        let saw_authorization = Arc::new(AtomicBool::new(false));
        let descriptor_seen = served_descriptor.clone();
        let relay_success = relayed_success.clone();
        let authorization_seen = saw_authorization.clone();
        let app = axum::Router::new().fallback(move |request: Request| async move {
            if request.headers().contains_key(header::AUTHORIZATION) {
                authorization_seen.store(true, Ordering::SeqCst);
                return StatusCode::UNAUTHORIZED.into_response();
            }
            if request.uri().path() != PEER_DESCRIPTOR_PATH {
                return StatusCode::NOT_FOUND.into_response();
            }
            descriptor_seen.store(true, Ordering::SeqCst);
            let Some((client, origin)) = upstream else {
                return axum::Json(descriptor).into_response();
            };
            let Some(path) = request.uri().path_and_query() else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            // Reqwest sends B's Host to B. Forward the query unchanged so B signs A's nonce.
            let Ok(response) = client
                .get(format!("{origin}{path}"))
                .timeout(DEADLINE)
                .send()
                .await
            else {
                return StatusCode::BAD_GATEWAY.into_response();
            };
            if !response.status().is_success() {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            let descriptor = json_body(response).await;
            if descriptor
                .get("peerIdentityProof")
                .and_then(Value::as_str)
                .is_some()
            {
                relay_success.store(true, Ordering::SeqCst);
            }
            axum::Json(descriptor).into_response()
        });
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url,
            served_descriptor,
            relayed_success,
            saw_authorization,
            task,
        }
    }
}

impl Drop for AlternateOrigin {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn git(root: &Path, args: &[&str]) {
    let status = ok(
        std::process::Command::new("git")
            .args(args)
            .current_dir(root)
            .status(),
        "run fixture git command",
    );
    assert!(status.success(), "git {args:?} failed");
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Ws {
    socket: Socket,
    next_id: u64,
}

impl Ws {
    async fn connect(daemon: &Daemon) -> Self {
        let url = daemon.origin.replacen("http", "ws", 1);
        let (socket, _) = ok(
            within(
                DEADLINE,
                connect_async(format!("{url}/ws")),
                "WS handshake timeout",
            )
            .await,
            "WS handshake",
        );
        let mut ws = Self { socket, next_id: 0 };
        ws.send(ClientFrame::Auth {
            token: daemon.bootstrap.token.clone(),
        })
        .await;
        assert!(matches!(ws.frame().await, ServerFrame::AuthOk { .. }));
        ws
    }

    async fn send(&mut self, frame: ClientFrame) {
        let encoded = ok(serde_json::to_string(&frame), "encode WS frame");
        ok(
            self.socket.send(Message::Text(encoded.into())).await,
            "send WS frame",
        );
    }

    async fn frame(&mut self) -> ServerFrame {
        within(
            DEADLINE,
            async {
                loop {
                    let message = ok(
                        some(self.socket.next().await, "receive WS frame"),
                        "read WS frame",
                    );
                    if let Message::Text(text) = message {
                        return ok(serde_json::from_str(&text), "decode WS frame");
                    }
                }
            },
            "WS frame deadline",
        )
        .await
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.next_id = self.next_id.saturating_add(1);
        let request_id = self.next_id.to_string();
        self.send(ClientFrame::Req {
            id: request_id.clone(),
            method: method.to_string(),
            params,
        })
        .await;
        loop {
            match self.frame().await {
                ServerFrame::Res {
                    id,
                    ok: true,
                    result,
                    ..
                } if id == request_id => {
                    return Ok(match result {
                        Some(value) => value,
                        None => Value::Null,
                    });
                }
                ServerFrame::Res { id, error, .. } if id == request_id => {
                    return Err(some(error, "WS RPC error"));
                }
                ServerFrame::TopicEvent { .. } if method == "peerLinks.subscribeThread" => {
                    panic!("topic update preceded the subscription reply")
                }
                _ => {}
            }
        }
    }

    async fn topic(&mut self, subscription_id: &str) -> Value {
        let expected = format!("peer-thread:{subscription_id}");
        loop {
            if let ServerFrame::TopicEvent { topic, payload } = self.frame().await
                && topic == expected
            {
                return payload;
            }
        }
    }
}

struct Sse {
    response: Response,
    buffered: String,
}

impl Sse {
    async fn next(&mut self) -> Option<(String, Value)> {
        loop {
            if let Some((frame, rest)) = self.buffered.split_once("\n\n") {
                let mut name = "";
                let mut data = "";
                for line in frame.lines() {
                    if let Some(value) = line.strip_prefix("event: ") {
                        name = value;
                    }
                    if let Some(value) = line.strip_prefix("data: ") {
                        data = value;
                    }
                }
                let event = if name.is_empty() {
                    None
                } else {
                    Some((
                        name.to_string(),
                        ok(serde_json::from_str(data), "parse SSE data"),
                    ))
                };
                self.buffered = rest.to_string();
                if event.is_some() {
                    return event;
                }
                continue;
            }
            match ok(self.response.chunk().await, "read SSE chunk") {
                Some(chunk) => self.buffered.push_str(&String::from_utf8_lossy(&chunk)),
                None => return None,
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_daemons_link_launch_read_send_stream_and_revoke() {
    let a = Daemon::start("Machine A").await;
    let b = Daemon::start("Machine B").await;
    let client = ok(
        Client::builder()
            .no_proxy()
            .connect_timeout(DEADLINE)
            .read_timeout(DEADLINE)
            .build(),
        "build HTTP client",
    );
    let mut settings = ok(
        b.handle.state().store.get_settings().await,
        "load B settings",
    );
    settings.worktrees_dir = Some(
        b.data_dir
            .path()
            .join("worktrees")
            .to_string_lossy()
            .into_owned(),
    );
    ok(
        b.handle.state().store.set_settings(&settings).await,
        "isolate B worktrees",
    );

    let a_project_dir = ok(tempfile::tempdir(), "create temp directory");
    let allowed_dir = ok(tempfile::tempdir(), "create temp directory");
    let denied_dir = ok(tempfile::tempdir(), "create temp directory");
    git(allowed_dir.path(), &["init", "-q", "-b", "main"]);
    git(
        allowed_dir.path(),
        &[
            "-c",
            "user.name=Peer Test",
            "-c",
            "user.email=peer@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Initial commit",
        ],
    );
    let a_project = a.add_project(a_project_dir.path(), "Caller project").await;
    let allowed_project = b.add_project(allowed_dir.path(), "Allowed").await;
    let denied_project = b.add_project(denied_dir.path(), "Denied").await;
    let a_thread = a.add_thread(&a_project).await;
    let preexisting = b.add_thread(&allowed_project).await;
    let denied_thread = b.add_thread(&denied_project).await;
    let fake_bin = ok(fake_acp_agent_bin_path(), "build fake ACP agent");
    b.handle.state().agent_manager.set_agent_override(
        "opencode",
        fake_bin.to_string_lossy().into_owned(),
        Vec::new(),
    );
    let source_token = some(
        a.handle
            .state()
            .mcp
            .provider()
            .grant(a_thread.id.clone(), "opencode".to_string())
            .await,
        "local A agent grant",
    )
    .token;
    let code = b.owner_post(&client, "/api/auth/pairing-token", json!({
        "purpose": "peer-link", "access": "approval-required", "label": "Acceptance grant",
        "peerGrant": {"projectIds": [allowed_project], "workspace": "worktree-only", "allowClientPairing": false},
    })).await;
    let code = string(&code, "/credential");
    let a_id = a.handle.state().environment_id.as_str();
    let b_id = b.handle.state().environment_id.as_str();
    let mut ws = Ws::connect(&a).await;

    let Err(plaintext) = ws
        .rpc(
            "peerLinks.link",
            json!({
                "url": "http://192.168.0.1", "pairingCode": code, "access": "approval-required",
            }),
        )
        .await
    else {
        panic!("plaintext non-loopback link was accepted")
    };
    assert_eq!(plaintext.code, "peer_link:incompatible");
    assert!(plaintext.message.contains("loopback"));
    let Err(mismatch) = ws
        .rpc(
            "peerLinks.link",
            json!({
                "url": b.origin, "expectedEnvironmentId": "wrong-environment", "pairingCode": code,
                "access": "approval-required",
            }),
        )
        .await
    else {
        panic!("mismatched descriptor was accepted")
    };
    let mismatch_body: Value = ok(serde_json::from_str(&mismatch.message), "parse mismatch");
    assert_eq!(string(&mismatch_body, "/answeredAs"), "Machine B");

    // An otherwise compatible descriptor answers as a third identity. Its OAuth route records
    // any request, so this exercises selection independently of A's explicit self check.
    let other_listener = ok(TcpListener::bind("127.0.0.1:0").await, "bind listener");
    let other_url = format!(
        "http://{}",
        ok(other_listener.local_addr(), "fixture address")
    );
    let contacted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let contacted_oauth = contacted.clone();
    let other = axum::Router::new()
        .route("/.well-known/t3/environment", axum::routing::get(|| async {
            axum::Json(json!({"environmentId": "another-env", "label": "Another environment", "capabilities": {"kingsCodePeerLinkProtocol": 1}}))
        }))
        .route("/oauth/token", axum::routing::post(move || async move {
            contacted_oauth.store(true, std::sync::atomic::Ordering::SeqCst);
            StatusCode::BAD_REQUEST
        }));
    let fixture = tokio::spawn(async move {
        let _ = axum::serve(other_listener, other).await;
    });
    let link = ok(
        ws.rpc(
            "peerLinks.link",
            json!({
                "url": other_url, "alternateUrls": [a.origin, b.origin, format!("{}/", b.origin)],
                "pairingCode": code, "access": "approval-required", "expectedEnvironmentId": b_id,
            }),
        )
        .await,
        "link A to B",
    );
    fixture.abort();
    assert!(!contacted.load(std::sync::atomic::Ordering::SeqCst));
    assert_ne!(a_id, b_id);
    assert_eq!(link.get("urls"), Some(&json!([b.origin])));
    assert_eq!(string(&link, "/environmentId"), b_id);
    assert!(link.get("bearerToken").is_none());
    let names = ok(
        ws.rpc("peerLinks.names", json!({})).await,
        "read link names",
    );
    assert_eq!(
        names,
        json!({"links": [{"environmentId": b_id, "label": "Machine B"}]})
    );
    let descriptor_response = ok(
        client
            .get(format!("{}{PEER_DESCRIPTOR_PATH}", b.origin))
            .send()
            .await,
        "fetch B public descriptor",
    );
    assert_eq!(descriptor_response.status(), StatusCode::OK);
    let descriptor = json_body(descriptor_response).await;
    assert_eq!(string(&descriptor, "/environmentId"), b_id);
    assert!(descriptor.get("peerIdentityProof").is_none());
    let public_key = string(&descriptor, "/capabilities/peerPublicKey").to_string();
    let malformed = ok(
        client
            .get(format!(
                "{}{PEER_DESCRIPTOR_PATH}?peerChallenge=invalid",
                b.origin
            ))
            .send()
            .await,
        "request descriptor with malformed challenge",
    );
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
    let impostor = AlternateOrigin::start(descriptor.clone(), None).await;
    let relay = AlternateOrigin::start(descriptor, Some((client.clone(), b.origin.clone()))).await;
    let mut stored = some(
        ok(
            a.handle.state().store.get_peer_link(b_id).await,
            "load outbound credential",
        ),
        "outbound credential",
    );
    assert_eq!(stored.peer_public_key.as_deref(), Some(public_key.as_str()));
    stored.urls_json = json!([impostor.url, relay.url]).to_string();
    ok(
        a.handle.state().store.upsert_peer_link(&stored).await,
        "store only impostor origins",
    );
    let impostor_health = ok(
        ws.rpc("peerLinks.list", json!({})).await,
        "check health with only impostor origins",
    );
    assert_eq!(string(&impostor_health, "/links/0/status"), "unreachable");
    assert!(string(&impostor_health, "/links/0/lastError").contains("identity mismatch"));
    stored.urls_json = json!([impostor.url, relay.url, b.origin]).to_string();
    ok(
        a.handle.state().store.upsert_peer_link(&stored).await,
        "prepend alternate origins to stored link",
    );
    let health = ok(
        ws.rpc("peerLinks.list", json!({})).await,
        "list link health",
    );
    assert_eq!(string(&health, "/links/0/status"), "reachable");
    let no_pairing = ok(
        ws.rpc("peerLinks.pairClient", json!({"environmentId": b_id}))
            .await,
        "check pairing grant",
    );
    assert_eq!(string(&no_pairing, "/reason"), "link_access");
    let peer_bearer = stored.bearer_token.as_str();

    let catalogue = json_body(ok(
        b.mcp(&client, peer_bearer, "tools/list", json!({}))
            .send()
            .await,
        "peer catalogue",
    ))
    .await;
    let mut names: Vec<_> = some(
        catalogue.pointer("/result/tools").and_then(Value::as_array),
        "peer tool list",
    )
    .iter()
    .map(|tool| string(tool, "/name"))
    .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "project_list",
            "thread_launch",
            "thread_list",
            "thread_read",
            "thread_send"
        ]
    );
    assert!(matches!(
        b.tool(&client, peer_bearer, "delegate_task", json!({}))
            .await,
        ToolReply::Unavailable
    ));
    let peers = a
        .tool(&client, &source_token, "peer_list", json!({}))
        .await
        .success();
    assert_eq!(
        peers,
        json!({"peers": [{"environmentId": b_id, "label": "Machine B", "access": "approval-required",
        "projects": [{"projectId": allowed_project, "name": "Allowed"}]}]})
    );
    a.tool(
        &client,
        &source_token,
        "peer_thread_list",
        json!({"environmentId": b_id, "projectId": denied_project}),
    )
    .await
    .failure();
    a.tool(
        &client,
        &source_token,
        "peer_thread_launch",
        json!({"environmentId": b_id, "projectId": denied_project, "prompt": "Denied"}),
    )
    .await
    .failure();
    a.tool(
        &client,
        &source_token,
        "peer_thread_read",
        json!({"environmentId": b_id, "threadId": denied_thread.id}),
    )
    .await
    .failure();
    a.tool(
        &client,
        &source_token,
        "peer_thread_send",
        json!({"environmentId": b_id, "threadId": preexisting.id, "message": "Denied"}),
    )
    .await
    .failure();
    assert!(
        ok(
            b.handle.state().store.list_turns(&preexisting.id).await,
            "pre-existing thread turns"
        )
        .is_empty()
    );

    let missing = b
        .tool(
            &client,
            peer_bearer,
            "thread_read",
            json!({"threadId": "missing"}),
        )
        .await
        .failure();
    let denied = b
        .tool(
            &client,
            peer_bearer,
            "thread_read",
            json!({"threadId": denied_thread.id}),
        )
        .await
        .failure();
    assert_eq!(denied, missing);
    for (route, extra) in [
        ("stream", ""),
        ("history", "&cursor=turns-before:1"),
        ("item", "&itemId=item-tool-test"),
    ] {
        let status = ok(
            b.thread_route(&client, route, &denied_thread.id, extra, peer_bearer)
                .send()
                .await,
            "denied direct thread read",
        )
        .status();
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    for (method, params) in [
        (
            "peerLinks.subscribeThread",
            json!({"environmentId": b_id, "threadId": denied_thread.id, "subscriptionId": "denied"}),
        ),
        (
            "peerLinks.threadHistoryPage",
            json!({"environmentId": b_id, "threadId": denied_thread.id, "cursor": "turns-before:1"}),
        ),
        (
            "peerLinks.threadItem",
            json!({"environmentId": b_id, "threadId": denied_thread.id, "itemId": "item-tool-test"}),
        ),
    ] {
        let Err(error) = ws.rpc(method, params).await else {
            panic!("expected denied thread response")
        };
        assert_eq!(error.code, "peer_thread:thread_not_found");
    }

    a.tool(
        &client,
        &source_token,
        "peer_thread_launch",
        json!({
            "environmentId": b_id, "projectId": allowed_project, "prompt": "Do not launch",
            "agentId": "opencode", "model": "unavailable-peer-model",
        }),
    )
    .await
    .failure();
    let launched = a.tool(&client, &source_token, "peer_thread_launch", json!({
        "environmentId": b_id, "projectId": allowed_project, "prompt": "report_prompt_text peer first turn",
        "title": "Remote test thread", "agentId": "opencode", "model": "Opus",
    })).await.success();
    let thread_id = string(&launched, "/threadId");
    assert_eq!(
        launched,
        json!({
            "environmentId": b_id, "threadId": thread_id, "started": true,
            "threadLink": format!("<t3-thread://v2/{b_id}/{thread_id}>"),
        })
    );
    let thread = ok(
        b.handle.state().store.get_thread(thread_id).await,
        "persisted B thread",
    );
    assert_eq!(thread.project_id, allowed_project);
    assert_eq!(thread.model.as_deref(), Some("opus"));
    assert_eq!(thread.workspace_mode, WorkspaceMode::Worktree);
    assert_eq!(thread.runtime_mode, RuntimeMode::ApprovalRequired);
    let origin = some(
        ok(
            b.handle
                .state()
                .store
                .get_peer_thread_origin(thread_id)
                .await,
            "thread origin",
        ),
        "persisted thread origin",
    );
    assert_eq!(origin.client_id, stored.issuer_session_id);
    assert_eq!(origin.runtime_ceiling, RuntimeMode::ApprovalRequired);
    assert!(
        b.handle
            .state()
            .store
            .set_thread_runtime_mode(thread_id, RuntimeMode::FullAccess)
            .await
            .is_err()
    );
    assert!(
        b.handle
            .state()
            .mcp
            .provider()
            .grant(thread_id.to_string(), "opencode".to_string())
            .await
            .is_none()
    );
    b.completed_turns(thread_id, 1).await;
    let listed = a
        .tool(
            &client,
            &source_token,
            "peer_thread_list",
            json!({"environmentId": b_id, "projectId": allowed_project}),
        )
        .await
        .success();
    assert_eq!(listed.get("total"), Some(&json!(2)));
    let read = a
        .tool(
            &client,
            &source_token,
            "peer_thread_read",
            json!({"environmentId": b_id, "threadId": thread_id}),
        )
        .await
        .success();
    let messages = some(
        read.get("messages").and_then(Value::as_array),
        "first turn messages",
    );
    assert!(
        messages
            .iter()
            .any(|message| string(message, "/role") == "assistant"
                && string(message, "/text").contains("peer first turn"))
    );

    let response = ok(
        b.thread_route(&client, "stream", thread_id, "", peer_bearer)
            .send()
            .await,
        "open B SSE",
    );
    assert_eq!(response.status(), StatusCode::OK);
    let mut sse = Sse {
        response,
        buffered: String::new(),
    };
    let (event, snapshot) = some(
        within(DEADLINE, sse.next(), "B snapshot deadline").await,
        "B snapshot",
    );
    assert_eq!(event, "snapshot");
    assert_eq!(string(&snapshot, "/thread/id"), thread_id);
    assert_eq!(
        snapshot.pointer("/thread/providerSessionId"),
        Some(&Value::Null)
    );
    assert_eq!(snapshot.pointer("/thread/worktreePath"), Some(&Value::Null));

    let subscription =
        json!({"environmentId": b_id, "threadId": thread_id, "subscriptionId": "live"});
    let proxy_snapshot = ok(
        ws.rpc("peerLinks.subscribeThread", subscription).await,
        "open A linked stream",
    );
    assert_eq!(string(&proxy_snapshot, "/snapshot/thread/id"), thread_id);
    let sent = a.tool(&client, &source_token, "peer_thread_send", json!({
        "environmentId": b_id, "threadId": thread_id, "message": "trigger_slow peer second turn",
    })).await.success();
    assert_eq!(sent, json!({"threadId": thread_id, "delivery": "started"}));
    within(
        DEADLINE,
        async {
            let (mut durable, mut delta) = (false, false);
            while !durable || !delta {
                let payload = ws.topic("live").await;
                match string(&payload, "/kind") {
                    "durable" => durable = true,
                    "delta" => delta = true,
                    kind => panic!("unexpected linked-thread topic event: {kind}"),
                }
            }
        },
        "A must deliver live durable events and deltas",
    )
    .await;
    b.completed_turns(thread_id, 2).await;

    let history = ok(
        ws.rpc(
            "peerLinks.threadHistoryPage",
            json!({
                "environmentId": b_id, "threadId": thread_id, "cursor": "turns-before:3",
            }),
        )
        .await,
        "read raw history",
    );
    assert_eq!(string(&history, "/thread/id"), thread_id);
    assert_eq!(history.get("historyStartTurnIndex"), Some(&Value::Null));
    let item = ok(ws.rpc("peerLinks.threadItem", json!({
        "environmentId": b_id, "threadId": thread_id, "itemId": "item-tool-missing", "revision": "test",
    })).await, "read raw item");
    assert_eq!(string(&item, "/snapshot/thread/id"), thread_id);
    assert_eq!(item.get("toolOutput"), Some(&Value::Null));

    let card = a
        .tool(
            &client,
            &source_token,
            "peer_link_request",
            json!({"reason": "Link for work", "requestedAccess": "read-only"}),
        )
        .await
        .success();
    let answer = json!({"threadId": a_thread.id, "turnItemId": string(&card, "/turnItemId"), "answer": {"type": "use-existing", "environmentId": b_id}});
    assert_eq!(
        ok(
            ws.rpc("peerLinks.answerRequest", answer.clone()).await,
            "answer request"
        ),
        Value::Null
    );
    let Err(duplicate) = ws.rpc("peerLinks.answerRequest", answer).await else {
        panic!("duplicate answer was accepted")
    };
    assert_eq!(duplicate.code, "peer_request:already_answered");

    let revoke = b
        .owner_post(
            &client,
            "/api/auth/clients/revoke",
            json!({"sessionId": stored.issuer_session_id}),
        )
        .await;
    assert_eq!(revoke.get("revoked"), Some(&Value::Bool(true)));
    within(
        REVOKE_DEADLINE,
        async {
            loop {
                let (event, value) = some(sse.next().await, "terminal B SSE event");
                if event == "error" {
                    assert_eq!(string(&value, "/reason"), "rejected");
                    break;
                }
            }
            assert!(
                sse.next().await.is_none(),
                "B emitted data after revocation"
            );
        },
        "B SSE revocation deadline",
    )
    .await;
    within(
        REVOKE_DEADLINE,
        async {
            loop {
                let payload = ws.topic("live").await;
                if string(&payload, "/kind") == "error" {
                    assert_eq!(string(&payload, "/error/reason"), "rejected");
                    assert_eq!(string(&payload, "/error/label"), "Machine B");
                    break;
                }
            }
        },
        "A linked subscription revocation deadline",
    )
    .await;
    let rejected = ok(
        b.mcp(&client, peer_bearer, "ping", json!({})).send().await,
        "fresh B MCP after revoke",
    );
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);
    let health = ok(
        ws.rpc("peerLinks.list", json!({})).await,
        "list after revoke",
    );
    assert_eq!(string(&health, "/links/0/status"), "unreachable");
    assert_eq!(
        ok(
            ws.rpc("peerLinks.unlink", json!({"environmentId": b_id}))
                .await,
            "unlink revoked peer"
        ),
        json!({"removed": true, "endedThere": true})
    );
    assert!(impostor.served_descriptor.load(Ordering::SeqCst));
    assert!(relay.served_descriptor.load(Ordering::SeqCst));
    assert!(relay.relayed_success.load(Ordering::SeqCst));
    assert!(!impostor.saw_authorization.load(Ordering::SeqCst));
    assert!(!relay.saw_authorization.load(Ordering::SeqCst));
    // An explicit full grant can delegate both kinds of code. Replacing its credential
    // through the same WS service must leave the old generation inactive on B.
    let delegated = b.owner_post(&client, "/api/auth/pairing-token", json!({
        "purpose": "peer-link", "access": "full-access",
        "peerGrant": {"projectIds": null, "workspace": "local-and-worktree", "allowClientPairing": true},
    })).await;
    ok(
        ws.rpc(
            "peerLinks.link",
            json!({
                "url": b.origin, "expectedEnvironmentId": b_id, "access": "full-access",
                "pairingCode": string(&delegated, "/credential"),
            }),
        )
        .await,
        "link with explicit delegated pairing",
    );
    let old = some(
        ok(
            a.handle.state().store.get_peer_link(b_id).await,
            "load full grant",
        ),
        "full grant",
    );
    let paired_client = ok(
        ws.rpc("peerLinks.pairClient", json!({"environmentId": b_id}))
            .await,
        "delegate client code",
    );
    assert_eq!(string(&paired_client, "/type"), "credential");
    assert!(!string(&paired_client, "/credential").is_empty());
    let paired_link = ok(
        ws.rpc(
            "peerLinks.pairLink",
            json!({"environmentId": b_id, "access": "read-only"}),
        )
        .await,
        "delegate read-only peer code",
    );
    assert_eq!(string(&paired_link, "/type"), "credential");
    let replacement = ok(
        ws.rpc(
            "peerLinks.link",
            json!({
                "url": b.origin, "expectedEnvironmentId": b_id, "access": "read-only",
                "pairingCode": string(&paired_link, "/credential"),
            }),
        )
        .await,
        "replace the credential",
    );
    assert_eq!(string(&replacement, "/access"), "read-only");
    let replaced = ok(
        b.mcp(&client, &old.bearer_token, "ping", json!({}))
            .send()
            .await,
        "old B credential after replace",
    );
    assert_eq!(replaced.status(), StatusCode::UNAUTHORIZED);
    let mut read_only = some(
        ok(
            a.handle.state().store.get_peer_link(b_id).await,
            "load read-only grant",
        ),
        "read-only grant",
    );
    let read_only_catalogue = json_body(ok(
        b.mcp(&client, &read_only.bearer_token, "tools/list", json!({}))
            .send()
            .await,
        "read-only catalogue",
    ))
    .await;
    let names: Vec<_> = some(
        read_only_catalogue
            .pointer("/result/tools")
            .and_then(Value::as_array),
        "read-only tools",
    )
    .iter()
    .map(|tool| string(tool, "/name"))
    .collect();
    assert_eq!(names, ["thread_list", "thread_read", "project_list"]);
    assert!(matches!(
        b.tool(
            &client,
            &read_only.bearer_token,
            "thread_send",
            json!({"threadId": thread_id, "message": "Denied"})
        )
        .await,
        ToolReply::Unavailable
    ));
    let mut read_ws = Ws::connect(&a).await;
    ok(
        read_ws
            .rpc(
                "peerLinks.subscribeThread",
                json!({
                    "environmentId": b_id, "threadId": thread_id, "subscriptionId": "read-only",
                }),
            )
            .await,
        "subscribe with read-only link",
    );
    assert_eq!(
        ok(
            read_ws
                .rpc(
                    "peerLinks.unsubscribeThread",
                    json!({"subscriptionId": "read-only"})
                )
                .await,
            "unsubscribe"
        ),
        json!({"unsubscribed": true})
    );
    read_only.peer_public_key = None;
    read_only.urls_json = json!([impostor.url, relay.url]).to_string();
    ok(
        a.handle.state().store.upsert_peer_link(&read_only).await,
        "store legacy link without a pinned key",
    );
    let Err(legacy) = read_ws
        .rpc(
            "peerLinks.threadHistoryPage",
            json!({"environmentId": b_id, "threadId": thread_id, "cursor": "turns-before:3"}),
        )
        .await
    else {
        panic!("legacy link was used without a pinned key")
    };
    let message = legacy.message.to_ascii_lowercase();
    assert!(
        message.contains("re-link") || message.contains("relink") || message.contains("link again"),
        "legacy link error should ask the user to link again"
    );
    assert!(!impostor.saw_authorization.load(Ordering::SeqCst));
    assert!(!relay.saw_authorization.load(Ordering::SeqCst));
    let _ = read_ws.socket.close(None).await;
    let _ = ws.socket.close(None).await;
    a.handle.shutdown().await;
    b.handle.shutdown().await;
}
