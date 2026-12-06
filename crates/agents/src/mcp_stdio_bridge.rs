//! A stdio front for KingsCode's loopback MCP server, for ACP agents that don't speak HTTP MCP.
//!
//! The ACP spec makes stdio the one MCP transport every agent supports; HTTP is optional and
//! advertised with `mcpCapabilities.http`. An agent without it (Antigravity, for one) is handed
//! a stdio `mcpServers` entry that runs the KingsCode app binary itself with
//! [`STDIO_BRIDGE_FLAG`] and the path of a private config file. That process reads one JSON-RPC
//! message per line on stdin, posts it to the daemon's `/mcp` endpoint with the session's bearer
//! token, and writes each reply as one line on stdout. It exits when stdin closes.
//!
//! The token is in the `0600` file, never on the command line, exactly as for Claude Code's
//! `--mcp-config`. The file and the token both end with the agent process's lease.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::native_mcp::is_loopback_http;

/// The first argument that turns the KingsCode app binary into the stdio bridge. The config
/// file's path follows it.
pub const STDIO_BRIDGE_FLAG: &str = "--kingscode-mcp-stdio";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// JSON-RPC "internal error", for replies the bridge makes up when the server can't answer.
const INTERNAL_ERROR: i64 = -32603;

/// How to start the bridge: a program and the arguments before the config file's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdioBridgeCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

impl StdioBridgeCommand {
    /// The bridge built into the running executable (the KingsCode app), or `None` when its
    /// path can't be found.
    pub fn current_exe() -> Option<Self> {
        match std::env::current_exe() {
            Ok(program) => Some(Self {
                program,
                args: vec![STDIO_BRIDGE_FLAG.to_string()],
            }),
            Err(_) => None,
        }
    }
}

/// The contents of the bridge's private config file.
#[derive(Clone, Serialize, Deserialize)]
pub struct StdioBridgeConfig {
    pub url: String,
    pub token: String,
}

impl std::fmt::Debug for StdioBridgeConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StdioBridgeConfig")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// Runs the bridge when this process was started as one (`<exe> --kingscode-mcp-stdio <path>`),
/// returning the exit code; `None` otherwise, so the caller goes on with its normal startup.
/// Call it first thing in `main`, before anything that could write to stdout.
pub fn run_if_requested() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(STDIO_BRIDGE_FLAG)) {
        return None;
    }
    let Some(path) = args.next() else {
        eprintln!("{STDIO_BRIDGE_FLAG} needs the path of its config file");
        return Some(2);
    };
    let config = match read_config(Path::new(&path)) {
        Ok(config) => config,
        Err(message) => {
            eprintln!("KingsCode MCP bridge: {message}");
            return Some(1);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("KingsCode MCP bridge: could not start: {err}");
            return Some(1);
        }
    };
    let input = tokio::io::BufReader::new(tokio::io::stdin());
    match runtime.block_on(serve(config, input, tokio::io::stdout())) {
        Ok(()) => Some(0),
        Err(message) => {
            eprintln!("KingsCode MCP bridge: {message}");
            Some(1)
        }
    }
}

fn read_config(path: &Path) -> Result<StdioBridgeConfig, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => return Err(format!("could not read {}: {err}", path.display())),
    };
    match serde_json::from_str(&text) {
        Ok(config) => Ok(config),
        Err(err) => Err(format!("invalid config file: {err}")),
    }
}

/// Forwards every line of `input` to the server and writes the replies to `output` until
/// `input` ends. Requests run concurrently, since a tool call may wait on the user or a child
/// agent for a long time; replies are written whole, one per line, as they arrive.
pub async fn serve<R, W>(config: StdioBridgeConfig, input: R, output: W) -> Result<(), String>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    // The token is only ever sent to the daemon's own loopback listener.
    if !is_loopback_http(&config.url) {
        return Err("the server URL is not a loopback HTTP address".to_string());
    }
    // Building any reqwest client panics without a rustls provider, even for plain HTTP.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    let http = match reqwest::Client::builder()
        .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        // A proxy must never see the token.
        .no_proxy()
        // A redirect would resend the token to wherever it points.
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(http) => http,
        Err(err) => return Err(format!("could not build the HTTP client: {err}")),
    };
    let forwarder = Forwarder {
        http,
        url: config.url,
        authorization: format!("Bearer {}", config.token),
    };

    let (replies, mut outbox) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(mut line) = outbox.recv().await {
            line.push('\n');
            if output.write_all(line.as_bytes()).await.is_err() || output.flush().await.is_err() {
                break;
            }
        }
    });

    // Dropping the set when input ends aborts calls still waiting: nobody is left to read them.
    let mut in_flight = JoinSet::new();
    let mut lines = input.lines();
    let ended = loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    let line = line.trim().to_string();
                    if line.is_empty() {
                        continue;
                    }
                    let forwarder = forwarder.clone();
                    let replies = replies.clone();
                    in_flight.spawn(async move {
                        if let Some(reply) = forwarder.forward(line).await {
                            let _ = replies.send(reply);
                        }
                    });
                }
                Ok(None) => break Ok(()),
                Err(err) => break Err(format!("could not read stdin: {err}")),
            },
            // Reap finished calls so the set doesn't grow over a long session.
            Some(_) = in_flight.join_next(), if !in_flight.is_empty() => {}
        }
    };
    drop(in_flight);
    drop(replies);
    let _ = writer.await;
    ended
}

#[derive(Clone)]
struct Forwarder {
    http: reqwest::Client,
    url: String,
    authorization: String,
}

impl Forwarder {
    /// Posts one message and returns the line to write back, if any.
    async fn forward(&self, line: String) -> Option<String> {
        // Ids are read only to answer for the server when it can't; the body goes as is.
        let ids = request_ids(&line);
        let sent = self
            .http
            .post(&self.url)
            .header(reqwest::header::AUTHORIZATION, &self.authorization)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .body(line)
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(err) => {
                return error_replies(&ids, &format!("could not reach KingsCode: {err}"));
            }
        };
        let status = response.status();
        if status == reqwest::StatusCode::ACCEPTED {
            return None;
        }
        let body = match response.bytes().await {
            Ok(body) => body,
            Err(err) => {
                return error_replies(&ids, &format!("lost KingsCode's answer: {err}"));
            }
        };
        // The server answers JSON-RPC errors (a bad message) as JSON too: pass those through.
        if let Ok(reply) = serde_json::from_slice::<Value>(&body)
            && (reply.is_object() || reply.is_array())
        {
            return Some(reply.to_string());
        }
        let message = if status == reqwest::StatusCode::UNAUTHORIZED {
            "this KingsCode session has ended".to_string()
        } else {
            format!("KingsCode answered HTTP {status}")
        };
        error_replies(&ids, &message)
    }
}

/// The ids of the requests in a message or batch; notifications and unreadable lines have none.
fn request_ids(line: &str) -> Vec<Value> {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Vec::new();
    };
    let messages = match message {
        Value::Array(messages) => messages,
        message => vec![message],
    };
    messages
        .into_iter()
        .filter(|message| message.get("method").is_some())
        .filter_map(|message| match message.get("id") {
            Some(id) if id.is_string() || id.is_number() => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// An error reply for each request, so the client never waits on an answer that won't come.
fn error_replies(ids: &[Value], message: &str) -> Option<String> {
    let mut replies: Vec<Value> = ids
        .iter()
        .map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": INTERNAL_ERROR, "message": message },
            })
        })
        .collect();
    match replies.len() {
        0 => None,
        1 => replies.pop().map(|reply| reply.to_string()),
        _ => Some(Value::Array(replies).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ids_of_requests_only() {
        assert_eq!(
            request_ids(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#),
            vec![json!(7)]
        );
        assert!(
            request_ids(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_empty()
        );
        // A response to a server request carries an id but no method.
        assert!(request_ids(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#).is_empty());
        assert_eq!(
            request_ids(
                r#"[{"jsonrpc":"2.0","id":"a","method":"ping"},{"jsonrpc":"2.0","method":"x"}]"#
            ),
            vec![json!("a")]
        );
        assert!(request_ids("not json").is_empty());
    }

    #[test]
    fn makes_one_error_per_request() {
        assert_eq!(error_replies(&[], "gone"), None);
        let Some(one) = error_replies(&[json!(1)], "gone") else {
            panic!("expected a reply");
        };
        let one: Value = match serde_json::from_str(&one) {
            Ok(value) => value,
            Err(err) => panic!("reply json: {err}"),
        };
        assert_eq!(one.pointer("/id"), Some(&json!(1)));
        assert_eq!(one.pointer("/error/message"), Some(&json!("gone")));
        let Some(two) = error_replies(&[json!(1), json!("b")], "gone") else {
            panic!("expected a reply");
        };
        assert!(two.starts_with('['));
    }

    #[test]
    fn config_debug_hides_the_token() {
        let config = StdioBridgeConfig {
            url: "http://127.0.0.1:1/mcp".to_string(),
            token: "tok-secret".to_string(),
        };
        assert!(!format!("{config:?}").contains("tok-secret"));
    }

    #[tokio::test]
    async fn refuses_a_server_that_is_not_loopback() {
        let config = StdioBridgeConfig {
            url: "http://example.com/mcp".to_string(),
            token: "tok".to_string(),
        };
        let result = serve(
            config,
            tokio::io::BufReader::new(&b""[..]),
            tokio::io::sink(),
        )
        .await;
        assert!(result.is_err());
    }
}
