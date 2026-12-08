//! Relays desktop loopback preview connections over the remote daemon's WebSocket tunnel.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tauri::Manager;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, oneshot};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_tungstenite::client_async_tls_with_config;
use tokio_tungstenite::tungstenite::{
    Message,
    client::IntoClientRequest,
    http::header::AUTHORIZATION,
    http::{HeaderValue, Uri},
    protocol::WebSocketConfig,
};
use tracing::instrument::WithSubscriber;
use url::Url;

use crate::LocalPreviewPort;

const TUNNEL_PREFIX: &str = "/api/preview-tunnel/";
const CHUNK_SIZE: usize = 16 * 1024;
const MAX_MESSAGE_SIZE: usize = 1024 * 1024;

#[derive(Clone)]
struct TunnelEndpoint {
    uri: Uri,
    authorization: HeaderValue,
}

impl TunnelEndpoint {
    fn new(http_base_url: &str, bearer_token: &str, tunnel_path: &str) -> Result<Self, String> {
        let uri = match websocket_uri(http_base_url, tunnel_path) {
            Ok(uri) => uri,
            Err(error) => return Err(error),
        };
        let Ok(mut authorization) = HeaderValue::from_str(&format!("Bearer {bearer_token}")) else {
            return Err("Invalid preview bearer token.".to_owned());
        };
        authorization.set_sensitive(true);
        Ok(Self { uri, authorization })
    }
}

struct Proxy {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl Proxy {
    async fn close(self) {
        let _ = self.stop.send(());
        let _ = self.task.await;
    }
}

#[derive(Default)]
struct Proxies {
    closed: bool,
    by_port: HashMap<u16, Proxy>,
}

/// Owns the desktop preview listeners and their connections until closed or shut down.
#[derive(Default)]
pub(crate) struct PreviewTunnelProxies(Mutex<Proxies>);

impl PreviewTunnelProxies {
    async fn open(&self, endpoint: TunnelEndpoint) -> Result<u16, String> {
        let mut proxies = self.0.lock().await;
        if proxies.closed {
            return Err("Preview proxies are shutting down.".to_owned());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await;
        let Ok(listener) = listener else {
            return Err("Could not bind a loopback preview port.".to_owned());
        };
        let Ok(address) = listener.local_addr() else {
            return Err("Could not read the loopback preview address.".to_owned());
        };
        let local_port = address.port();
        let (stop, stopped) = oneshot::channel();
        let task = tokio::spawn(serve(listener, endpoint, stopped));
        proxies.by_port.insert(local_port, Proxy { stop, task });
        Ok(local_port)
    }

    async fn close(&self, local_port: u16) {
        let mut proxies = self.0.lock().await;
        if let Some(proxy) = proxies.by_port.remove(&local_port) {
            proxy.close().await;
        }
    }

    async fn shutdown(&self) {
        let mut proxies = self.0.lock().await;
        proxies.closed = true;
        for (_, proxy) in proxies.by_port.drain() {
            proxy.close().await;
        }
    }
}

fn websocket_uri(http_base_url: &str, tunnel_path: &str) -> Result<Uri, String> {
    const INVALID_URL: &str = "The preview HTTP base URL must be an http or https URL.";
    const INVALID_PATH: &str = "Invalid preview tunnel path.";
    let Ok(mut url) = Url::parse(http_base_url) else {
        return Err(INVALID_URL.to_owned());
    };
    let scheme = match url.scheme() {
        "http" => "ws",
        "https" => "wss",
        _ => return Err(INVALID_URL.to_owned()),
    };
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.set_scheme(scheme).is_err()
    {
        return Err(INVALID_URL.to_owned());
    }
    if !tunnel_path
        .strip_prefix(TUNNEL_PREFIX)
        .is_some_and(|token| !token.is_empty())
        || tunnel_path.contains("..")
        || tunnel_path.contains(['?', '#'])
        || tunnel_path.chars().any(char::is_whitespace)
    {
        return Err(INVALID_PATH.to_owned());
    }
    url.set_path(tunnel_path);
    // Reject paths that URL normalization would rewrite, including encoded dot segments.
    if url.path() != tunnel_path {
        return Err(INVALID_PATH.to_owned());
    }
    url.set_query(None);
    url.set_fragment(None);
    url.as_str().parse().map_err(|_| INVALID_PATH.to_owned())
}

async fn serve(
    listener: TcpListener,
    endpoint: TunnelEndpoint,
    mut stopped: oneshot::Receiver<()>,
) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = &mut stopped => break,
            _ = connections.join_next(), if !connections.is_empty() => {},
            accepted = listener.accept() => {
                let Ok((tcp, _)) = accepted else {
                    break;
                };
                connections.spawn(relay(tcp, endpoint.clone()));
            }
        }
    }
    drop(listener);
    connections.shutdown().await;
}

async fn relay(mut tcp: TcpStream, endpoint: TunnelEndpoint) {
    let Ok(mut request) = endpoint.uri.clone().into_client_request() else {
        return;
    };
    request
        .headers_mut()
        .insert(AUTHORIZATION, endpoint.authorization);
    let Some(host) = endpoint.uri.host() else {
        return;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = match endpoint.uri.port_u16() {
        Some(port) => port,
        None if endpoint.uri.scheme_str() == Some("wss") => 443,
        None => 80,
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(CHUNK_SIZE)
        .write_buffer_size(CHUNK_SIZE)
        .max_write_buffer_size(4 * CHUNK_SIZE)
        .max_message_size(Some(MAX_MESSAGE_SIZE))
        .max_frame_size(Some(MAX_MESSAGE_SIZE));
    let connect = async {
        // Passing a host/port tuple keeps IPv6 address parsing unambiguous.
        let Ok(socket) = TcpStream::connect((host, port)).await else {
            return None;
        };
        // Tungstenite traces the serialized upgrade request, including both secrets.
        client_async_tls_with_config(request, socket, Some(config), None)
            .with_subscriber(tracing::subscriber::NoSubscriber::default())
            .await
            .ok()
    };
    let Ok(Some((websocket, _))) = timeout(Duration::from_secs(10), connect).await else {
        return;
    };
    let (mut ws_write, mut ws_read) = websocket.split();
    let (mut tcp_read, mut tcp_write) = tcp.split();
    // Each direction awaits its writes before reading more, while allowing the other
    // direction to keep moving if a peer stops reading.
    let to_websocket = async {
        let mut buffer = [0; CHUNK_SIZE];
        while let Ok(read) = tcp_read.read(&mut buffer).await {
            let Some(bytes) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
                break;
            };
            if ws_write
                .send(Message::Binary(bytes.to_owned().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    };
    let to_tcp = async {
        while let Some(Ok(message)) = ws_read.next().await {
            match message {
                Message::Binary(bytes) if tcp_write.write_all(&bytes).await.is_ok() => {}
                // Tungstenite sends the automatic Pong on the next read or write.
                Message::Ping(_) | Message::Pong(_) => {}
                _ => break,
            }
        }
    };
    tokio::select! {
        () = to_websocket => {},
        () = to_tcp => {},
    }
    drop(tcp);
    let _ = timeout(Duration::from_millis(100), ws_write.close()).await;
}

/// Opens a loopback proxy to an authenticated remote preview tunnel.
#[tauri::command]
pub(crate) async fn open_preview_tunnel_proxy(
    state: tauri::State<'_, PreviewTunnelProxies>,
    http_base_url: String,
    bearer_token: String,
    tunnel_path: String,
) -> Result<LocalPreviewPort, String> {
    let endpoint = match TunnelEndpoint::new(&http_base_url, &bearer_token, &tunnel_path) {
        Ok(endpoint) => endpoint,
        Err(error) => return Err(error),
    };
    state
        .open(endpoint)
        .await
        .map(|local_port| LocalPreviewPort { local_port })
}

/// Closes the loopback listener and its active connections, if present.
#[tauri::command]
pub(crate) async fn close_preview_tunnel_proxy(
    state: tauri::State<'_, PreviewTunnelProxies>,
    local_port: u16,
) -> Result<(), String> {
    state.close(local_port).await;
    Ok(())
}

/// Stops all direct preview proxies during app exit.
pub(crate) async fn shutdown(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<PreviewTunnelProxies>() {
        state.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::accept_hdr_async;
    use tokio_tungstenite::tungstenite::{
        handshake::server::{Request, Response},
        http::header::ORIGIN,
    };

    const PATH: &str = "/api/preview-tunnel/test-token";

    fn require_ok<T, E: std::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }

    #[test]
    fn validates_and_converts_tunnel_urls() {
        for (base, expected) in [
            ("http://host:8080", "ws://host:8080"),
            ("https://host:8443", "wss://host:8443"),
            ("https://[::1]", "wss://[::1]"),
        ] {
            assert_eq!(
                require_ok(websocket_uri(base, PATH)).to_string(),
                format!("{expected}{PATH}")
            );
        }
        for base in ["localhost", "file:///tmp", "ws://host", "http://user@host"] {
            assert!(websocket_uri(base, PATH).is_err(), "accepted {base}");
        }
        for path in [
            "//otherhost/api/preview-tunnel/test-token",
            "/api/preview-tunnel/",
            "/api/preview-tunnel/../test-token",
            "/api/preview-tunnel/%2e%2e/test-token",
            "/api/preview-tunnel/test-token?query",
            "/api/preview-tunnel/test-token#fragment",
            "/api/preview-tunnel/test token",
            "/api/preview-tunnel/test\ttoken",
        ] {
            assert!(
                websocket_uri("http://host", path).is_err(),
                "accepted {path}"
            );
        }
    }

    #[tokio::test]
    async fn relays_authenticated_binary_frames_and_closes_the_connection() {
        require_ok(
            timeout(Duration::from_secs(5), async {
                let listener = require_ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await);
                let base = format!("http://{}", require_ok(listener.local_addr()));
                let server = tokio::spawn(async move {
                    let (socket, _) = require_ok(listener.accept().await);
                    // The WebSocket upgrade callback's error response is defined by tungstenite.
                    #[allow(clippy::result_large_err)]
                    let authenticate = |request: &Request, response: Response| {
                        assert_eq!(request.uri().path(), PATH);
                        assert_eq!(
                            request.headers().get(AUTHORIZATION),
                            Some(&HeaderValue::from_static("Bearer test-bearer"))
                        );
                        assert!(!request.headers().contains_key(ORIGIN));
                        Ok(response)
                    };
                    let mut ws = require_ok(accept_hdr_async(socket, authenticate).await);
                    require_ok(ws.send(Message::Ping(b"ping".to_vec().into())).await);
                    let Some(Ok(Message::Pong(bytes))) = ws.next().await else {
                        panic!("expected a pong from the proxy");
                    };
                    assert_eq!(bytes.as_ref(), b"ping");
                    require_ok(ws.send(Message::Binary(b"ready".to_vec().into())).await);
                    while let Some(Ok(Message::Binary(bytes))) = ws.next().await {
                        require_ok(ws.send(Message::Binary(bytes)).await);
                    }
                });

                let proxies = PreviewTunnelProxies::default();
                let endpoint = require_ok(TunnelEndpoint::new(&base, "test-bearer", PATH));
                let port = require_ok(proxies.open(endpoint).await);
                let local = (Ipv4Addr::LOCALHOST, port);
                let mut client = require_ok(TcpStream::connect(local).await);
                // Wait for the ping exchange before sending TCP bytes.
                let mut ready = [0; 5];
                require_ok(client.read_exact(&mut ready).await);
                assert_eq!(&ready, b"ready");
                let payload = b"\0\xffpreview bytes";
                require_ok(client.write_all(payload).await);
                let mut echoed = [0; 15];
                require_ok(client.read_exact(&mut echoed).await);
                assert_eq!(&echoed, payload);

                proxies.close(port).await;
                proxies.close(port).await;
                assert_eq!(require_ok(client.read(&mut echoed).await), 0);
                assert!(TcpStream::connect(local).await.is_err());
                require_ok(server.await);
            })
            .await,
        );
    }
}
