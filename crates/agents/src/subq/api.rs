//! SubQ's OpenAI-compatible Chat Completions API: endpoint and key lookup, requests, the SSE
//! stream reader, and token pricing.
//!
//! Savant rejects several common OpenAI parameters with a 400 (any `temperature` other than 1,
//! `reasoning_effort: "none"`, `max_completion_tokens`, `logprobs`, forced `tool_choice`), so
//! requests built here send only `max_tokens`, `reasoning_effort` and `tool_choice: "auto"`.

use std::collections::BTreeMap;
use std::time::Duration;

use kingscode_protocol::AgentConfigValue;
use serde_json::{Value, json};

/// SubQ's API root, unless `SUBQ_BASE_URL` names another.
pub(crate) const DEFAULT_BASE_URL: &str = "https://api.subq.ai/v1";
/// Environment variable holding the SubQ API key (from console.subq.ai/api-keys).
pub(crate) const API_KEY_ENV: &str = "SUBQ_API_KEY";
/// Optional environment variable overriding [`DEFAULT_BASE_URL`].
pub(crate) const BASE_URL_ENV: &str = "SUBQ_BASE_URL";
/// Model used when a turn asks for none (or for `default`).
pub(crate) const DEFAULT_MODEL: &str = "subq-savant-latest";
/// Savant's context window.
pub(crate) const CONTEXT_WINDOW_TOKENS: u64 = 4_000_000;
/// Effort used when a turn asks for none; Savant's own default.
pub(crate) const DEFAULT_EFFORT: &str = "high";
/// Effort levels Savant accepts. It always reasons, so there is no `none`.
pub(crate) const EFFORT_LEVELS: [&str; 3] = ["low", "high", "max"];

/// Chat models offered in the model picker, as `(id, name, description)`. Snap models are
/// decision models on a separate endpoint and cannot chat, so they are never listed.
pub(crate) const CHAT_MODELS: [(&str, &str, &str); 2] = [
    (
        DEFAULT_MODEL,
        "Savant (latest)",
        "Always the newest Savant release. 4M-token context.",
    ),
    (
        "subq-savant-1.4",
        "Savant 1.4",
        "Pinned Savant release. 4M-token context.",
    ),
];

/// USD per million input, cached input and output tokens (Savant pricing).
const INPUT_USD_PER_MTOK: f64 = 0.10;
const CACHED_INPUT_USD_PER_MTOK: f64 = 0.01;
const OUTPUT_USD_PER_MTOK: f64 = 0.50;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest silence tolerated mid-stream. Savant can think for a while before its first token.
const READ_TIMEOUT: Duration = Duration::from_secs(600);

/// Where to send requests and the key to send with them.
#[derive(Debug, Clone)]
pub(crate) struct Endpoint {
    pub(crate) base_url: String,
    pub(crate) api_key: String,
}

impl Endpoint {
    /// Reads the key (and optional base URL) from the agent's environment.
    ///
    /// # Errors
    /// Returns a message for the user when no key is set.
    pub(crate) fn from_env(env: &BTreeMap<String, String>) -> Result<Self, String> {
        let api_key = match env.get(API_KEY_ENV).map(|key| key.trim()) {
            Some(key) if !key.is_empty() => key.to_string(),
            _ => return Err(missing_key_message()),
        };
        let base_url = match env.get(BASE_URL_ENV).map(|url| url.trim()) {
            Some(url) if !url.is_empty() => url.trim_end_matches('/').to_string(),
            _ => DEFAULT_BASE_URL.to_string(),
        };
        Ok(Self { base_url, api_key })
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }
}

/// What to tell the user when `SUBQ_API_KEY` is missing.
pub(crate) fn missing_key_message() -> String {
    format!(
        "Add your SubQ API key ({API_KEY_ENV}) in Settings → Providers → SubQ. Keys are at console.subq.ai/api-keys."
    )
}

/// A failed request, worded for the user.
#[derive(Debug, Clone)]
pub(crate) struct ApiError {
    pub(crate) message: String,
    /// The key was missing, invalid or not allowed to use the model.
    pub(crate) auth: bool,
    /// Worth trying again (rate limits, server errors, dropped connections).
    pub(crate) retryable: bool,
    /// Seconds the server asked us to wait, from `Retry-After`.
    pub(crate) retry_after_secs: Option<u64>,
}

impl ApiError {
    pub(crate) fn transport(err: &reqwest::Error) -> Self {
        let retryable = err.is_timeout() || err.is_connect() || err.is_request() || err.is_body();
        Self {
            message: format!("Couldn't reach SubQ: {err}"),
            auth: false,
            retryable,
            retry_after_secs: None,
        }
    }
}

/// Builds the HTTP client used for every SubQ request.
///
/// # Errors
/// Fails only if TLS cannot be set up.
pub(crate) fn http_client() -> Result<reqwest::Client, String> {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    match reqwest::Client::builder()
        .user_agent(concat!("KingsCode/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .build()
    {
        Ok(client) => Ok(client),
        Err(err) => Err(format!("Couldn't set up a connection to SubQ: {err}")),
    }
}

/// The model to request: `requested` unless it is empty or `default`.
pub(crate) fn chat_model(requested: Option<&str>) -> String {
    match requested.map(str::trim) {
        Some(model) if !model.is_empty() && model != "default" => model.to_string(),
        _ => DEFAULT_MODEL.to_string(),
    }
}

/// The `reasoning_effort` to send: the turn's `effort` value when Savant accepts it.
pub(crate) fn reasoning_effort(config_values: &[AgentConfigValue]) -> &'static str {
    let requested = config_values
        .iter()
        .find(|value| value.config_id == "effort")
        .map(|value| value.value.trim().to_ascii_lowercase());
    match requested {
        Some(level) => match EFFORT_LEVELS.iter().find(|known| **known == level) {
            Some(known) => known,
            None => DEFAULT_EFFORT,
        },
        None => DEFAULT_EFFORT,
    }
}

/// Sends a Chat Completions request and returns the response once its status is a success.
///
/// # Errors
/// Returns an [`ApiError`] for a transport failure or a non-success status.
pub(crate) async fn post_chat<B>(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    body: &B,
    streaming: bool,
) -> Result<reqwest::Response, ApiError>
where
    B: serde::Serialize + ?Sized,
{
    let payload = match serde_json::to_vec(body) {
        Ok(bytes) => bytes,
        Err(err) => {
            return Err(ApiError {
                message: format!("Couldn't encode the SubQ request: {err}"),
                auth: false,
                retryable: false,
                retry_after_secs: None,
            });
        }
    };
    let request = client
        .post(endpoint.url("chat/completions"))
        .bearer_auth(&endpoint.api_key)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(
            reqwest::header::ACCEPT,
            if streaming {
                "text/event-stream"
            } else {
                "application/json"
            },
        )
        .body(payload);
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => return Err(ApiError::transport(&err)),
    };
    check_status(response).await
}

/// Lists the model ids the key can use (`GET /models`).
///
/// # Errors
/// Returns an [`ApiError`] for a transport failure or a non-success status.
pub(crate) async fn list_models(
    client: &reqwest::Client,
    endpoint: &Endpoint,
) -> Result<Vec<String>, ApiError> {
    let request = client
        .get(endpoint.url("models"))
        .bearer_auth(&endpoint.api_key)
        .timeout(Duration::from_secs(15));
    let response = match request.send().await {
        Ok(response) => response,
        Err(err) => return Err(ApiError::transport(&err)),
    };
    let response = match check_status(response).await {
        Ok(response) => response,
        Err(err) => return Err(err),
    };
    let body: Value = match response.bytes().await {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(_) => Value::Null,
        },
        Err(err) => return Err(ApiError::transport(&err)),
    };
    let ids = match body.get("data").and_then(Value::as_array) {
        Some(models) => models
            .iter()
            .filter_map(|model| model.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    };
    Ok(ids)
}

/// One non-streaming completion of `prompt`, for short text such as titles and commit messages.
///
/// # Errors
/// Returns an [`ApiError`] when the request fails or the reply has no text.
pub(crate) async fn complete_once(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    model: &str,
    effort: &str,
    prompt: &str,
) -> Result<String, ApiError> {
    let body = json!({
        "model": model,
        "messages": [{ "role": "user", "content": prompt }],
        "stream": false,
        // Savant's reasoning counts against this budget; SubQ recommends more than 16k.
        "max_tokens": 16_384,
        "reasoning_effort": effort,
    });
    let response = match post_chat(client, endpoint, &body, false).await {
        Ok(response) => response,
        Err(err) => return Err(err),
    };
    let reply: Value = match response.bytes().await {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(err) => {
                return Err(ApiError {
                    message: format!("SubQ sent a reply KingsCode couldn't read: {err}"),
                    auth: false,
                    retryable: false,
                    retry_after_secs: None,
                });
            }
        },
        Err(err) => return Err(ApiError::transport(&err)),
    };
    match reply
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::trim)
    {
        Some(text) if !text.is_empty() => Ok(text.to_string()),
        _ => Err(ApiError {
            message: "SubQ replied without any text".to_string(),
            auth: false,
            retryable: false,
            retry_after_secs: None,
        }),
    }
}

async fn check_status(response: reqwest::Response) -> Result<reqwest::Response, ApiError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let retry_after_secs = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let body = match response.text().await {
        Ok(text) => text,
        Err(_) => String::new(),
    };
    let detail = error_detail(&body);
    let code = status.as_u16();
    let auth = code == 401 || code == 403;
    let retryable = code == 408 || code == 409 || code == 429 || code >= 500;
    let message = if code == 401 {
        format!(
            "SubQ rejected the API key ({API_KEY_ENV}). Check it in Settings → Providers → SubQ."
        )
    } else {
        match detail {
            Some(detail) => format!("SubQ returned {code}: {detail}"),
            None => format!("SubQ returned {code}"),
        }
    };
    Err(ApiError {
        message,
        auth,
        retryable,
        retry_after_secs,
    })
}

/// The `error.message` (or a short body) of a failed response.
fn error_detail(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let message = value
            .pointer("/error/message")
            .or_else(|| value.get("message"))
            .or_else(|| value.get("detail"))
            .and_then(Value::as_str);
        if let Some(message) = message {
            return Some(message.trim().to_string());
        }
    }
    let mut short: String = trimmed.chars().take(400).collect();
    if short.len() < trimmed.len() {
        short.push('…');
    }
    Some(short)
}

/// One `data:` payload from a server-sent event stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SseItem {
    Data(String),
    Done,
}

/// A parser buffer that grew past this (for one huge event) is freed once it is drained.
const SSE_BUFFER_RETAIN_BYTES: usize = 1024 * 1024;

/// Splits a byte stream into SSE `data:` lines, holding a partial line until it completes.
/// Lines are read in place: consumed bytes are dropped once per `push`, not once per line.
#[derive(Debug, Default)]
pub(crate) struct SseParser {
    pending: Vec<u8>,
    /// Bytes of `pending` before this were consumed.
    start: usize,
    /// Bytes of `pending` before this hold no newline (so a long line is scanned once).
    scanned: usize,
}

impl SseParser {
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Vec<SseItem> {
        self.pending.extend_from_slice(bytes);
        let mut items = Vec::new();
        loop {
            let from = self.scanned.max(self.start);
            let newline = match self.pending.get(from..) {
                Some(rest) => rest.iter().position(|byte| *byte == b'\n'),
                None => None,
            };
            let Some(offset) = newline else {
                self.scanned = self.pending.len();
                break;
            };
            let end = from + offset;
            if let Some(line) = self.pending.get(self.start..end) {
                parse_sse_line(line, &mut items);
            }
            self.start = end + 1;
            self.scanned = self.start;
        }
        self.compact();
        items
    }

    /// Drops the consumed bytes, keeping only a partial line.
    fn compact(&mut self) {
        if self.start == 0 {
            return;
        }
        if self.start >= self.pending.len() {
            if self.pending.capacity() > SSE_BUFFER_RETAIN_BYTES {
                self.pending = Vec::new();
            } else {
                self.pending.clear();
            }
        } else {
            self.pending.drain(..self.start);
        }
        self.scanned = self.scanned.saturating_sub(self.start);
        self.start = 0;
    }
}

/// Adds the item of one SSE line (without its `\n`) to `items`, if it is a `data:` line.
fn parse_sse_line(line: &[u8], items: &mut Vec<SseItem>) {
    let text = String::from_utf8_lossy(line);
    let text = text.trim_end_matches(['\n', '\r']);
    if let Some(data) = text.strip_prefix("data:") {
        let data = data.trim_start();
        if data == "[DONE]" {
            items.push(SseItem::Done);
        } else if !data.is_empty() {
            items.push(SseItem::Data(data.to_string()));
        }
    }
}

/// Token counts SubQ reported for one request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) prompt_tokens: u64,
    pub(crate) completion_tokens: u64,
    pub(crate) cached_tokens: u64,
}

impl Usage {
    fn from_value(value: &Value) -> Option<Self> {
        let prompt_tokens = value.get("prompt_tokens").and_then(Value::as_u64);
        let completion_tokens = value.get("completion_tokens").and_then(Value::as_u64);
        if prompt_tokens.is_none() && completion_tokens.is_none() {
            return None;
        }
        let cached_tokens = value
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Value::as_u64);
        Some(Self {
            prompt_tokens: match prompt_tokens {
                Some(n) => n,
                None => 0,
            },
            completion_tokens: match completion_tokens {
                Some(n) => n,
                None => 0,
            },
            cached_tokens: match cached_tokens {
                Some(n) => n,
                None => 0,
            },
        })
    }

    /// What the request cost in USD at Savant's prices.
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn cost_usd(&self) -> f64 {
        let cached = self.cached_tokens.min(self.prompt_tokens);
        let uncached = self.prompt_tokens - cached;
        (uncached as f64 * INPUT_USD_PER_MTOK
            + cached as f64 * CACHED_INPUT_USD_PER_MTOK
            + self.completion_tokens as f64 * OUTPUT_USD_PER_MTOK)
            / 1_000_000.0
    }
}

/// A tool call as the stream builds it up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ToolCallDraft {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) arguments: String,
}

/// Text the latest chunk added.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ChunkDelta {
    pub(crate) reasoning: Option<String>,
    pub(crate) text: Option<String>,
}

/// Everything one streamed completion produced so far.
#[derive(Debug, Default)]
pub(crate) struct StreamedReply {
    pub(crate) text: String,
    pub(crate) tool_calls: Vec<(u64, ToolCallDraft)>,
    pub(crate) finish_reason: Option<String>,
    pub(crate) usage: Option<Usage>,
}

impl StreamedReply {
    /// Whether anything worth keeping has arrived.
    pub(crate) fn has_output(&self) -> bool {
        !self.text.is_empty() || !self.tool_calls.is_empty()
    }

    /// Folds one `chat.completion.chunk` in.
    ///
    /// # Errors
    /// Returns the error message of an in-stream `error` object.
    pub(crate) fn apply(&mut self, chunk: &Value) -> Result<ChunkDelta, String> {
        if let Some(error) = chunk.get("error") {
            let message = match error.get("message").and_then(Value::as_str) {
                Some(message) => message.to_string(),
                None => error.to_string(),
            };
            return Err(message);
        }
        if let Some(usage) = chunk.get("usage").and_then(Usage::from_value) {
            self.usage = Some(usage);
        }
        let mut delta = ChunkDelta::default();
        let Some(choice) = chunk.pointer("/choices/0") else {
            return Ok(delta);
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_string());
        }
        let Some(change) = choice.get("delta") else {
            return Ok(delta);
        };
        let reasoning = change
            .get("reasoning")
            .or_else(|| change.get("reasoning_content"))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty());
        if let Some(reasoning) = reasoning {
            delta.reasoning = Some(reasoning.to_string());
        }
        if let Some(text) = change
            .get("content")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            self.text.push_str(text);
            delta.text = Some(text.to_string());
        }
        if let Some(calls) = change.get("tool_calls").and_then(Value::as_array) {
            for call in calls {
                self.apply_tool_call(call);
            }
        }
        Ok(delta)
    }

    fn apply_tool_call(&mut self, call: &Value) {
        let index = match call.get("index").and_then(Value::as_u64) {
            Some(index) => index,
            None => match u64::try_from(self.tool_calls.len()) {
                Ok(len) => len,
                Err(_) => 0,
            },
        };
        let position = match self.tool_calls.iter().position(|(i, _)| *i == index) {
            Some(position) => position,
            None => {
                self.tool_calls.push((index, ToolCallDraft::default()));
                self.tool_calls.len() - 1
            }
        };
        let Some((_, draft)) = self.tool_calls.get_mut(position) else {
            return;
        };
        if let Some(id) = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            draft.id = id.to_string();
        }
        if let Some(function) = call.get("function") {
            if let Some(name) = function.get("name").and_then(Value::as_str) {
                draft.name.push_str(name);
            }
            if let Some(arguments) = function.get("arguments").and_then(Value::as_str) {
                draft.arguments.push_str(arguments);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn endpoint_needs_a_key_and_defaults_the_base_url() {
        assert!(Endpoint::from_env(&env(&[])).is_err());
        assert!(Endpoint::from_env(&env(&[(API_KEY_ENV, "  ")])).is_err());
        let Ok(endpoint) = Endpoint::from_env(&env(&[(API_KEY_ENV, " sk-1 ")])) else {
            panic!("a key should be enough");
        };
        assert_eq!(endpoint.api_key, "sk-1");
        assert_eq!(
            endpoint.url("chat/completions"),
            "https://api.subq.ai/v1/chat/completions"
        );
        let Ok(custom) = Endpoint::from_env(&env(&[
            (API_KEY_ENV, "sk-1"),
            (BASE_URL_ENV, "http://localhost:9000/v1/"),
        ])) else {
            panic!("a key should be enough");
        };
        assert_eq!(custom.url("/models"), "http://localhost:9000/v1/models");
    }

    #[test]
    fn model_and_effort_fall_back_to_savant_defaults() {
        assert_eq!(chat_model(None), DEFAULT_MODEL);
        assert_eq!(chat_model(Some("default")), DEFAULT_MODEL);
        assert_eq!(chat_model(Some("subq-savant-1.4")), "subq-savant-1.4");
        let effort = |value: &str| {
            reasoning_effort(&[AgentConfigValue {
                config_id: "effort".to_string(),
                value: value.to_string(),
            }])
        };
        assert_eq!(reasoning_effort(&[]), "high");
        assert_eq!(effort("MAX"), "max");
        assert_eq!(effort("low"), "low");
        // Savant rejects `none` (and anything else unknown), so it is never sent.
        assert_eq!(effort("none"), "high");
        assert_eq!(effort("medium"), "high");
    }

    #[test]
    fn sse_parser_joins_split_lines_and_stops_at_done() {
        let mut parser = SseParser::default();
        assert!(parser.push(b"data: {\"a\"").is_empty());
        assert_eq!(
            parser.push(b":1}\r\n\r\n: keep-alive\n"),
            vec![SseItem::Data("{\"a\":1}".to_string())]
        );
        assert_eq!(
            parser.push(b"event: x\ndata: [DONE]\n"),
            vec![SseItem::Done]
        );
    }

    #[test]
    fn sse_parser_handles_lines_split_across_chunks() {
        let mut parser = SseParser::default();
        let mut items = Vec::new();
        for piece in [
            &b"da"[..],
            b"ta: {\"x\"",
            b":\"h\xc3",
            b"\xa9\"}",
            b"\r",
            b"\n",
        ] {
            items.extend(parser.push(piece));
        }
        assert_eq!(
            items,
            vec![SseItem::Data("{\"x\":\"h\u{e9}\"}".to_string())]
        );
        // Nothing is left over once the line completed.
        assert!(parser.pending.is_empty());
        assert_eq!((parser.start, parser.scanned), (0, 0));
    }

    #[test]
    fn sse_parser_handles_crlf_and_several_events_in_one_chunk() {
        let mut parser = SseParser::default();
        assert_eq!(
            parser.push(b"data: 1\r\n\r\ndata:2\n\n: comment\r\nevent: e\r\ndata: 3\r\n\r\ndata: [DONE]\r\ndata: par"),
            vec![
                SseItem::Data("1".to_string()),
                SseItem::Data("2".to_string()),
                SseItem::Data("3".to_string()),
                SseItem::Done,
            ]
        );
        // The partial line is kept, moved to the front, and completed by the next chunk.
        assert_eq!(parser.pending, b"data: par".to_vec());
        assert_eq!(
            parser.push(b"tial\n"),
            vec![SseItem::Data("partial".to_string())]
        );
        assert!(parser.push(b"").is_empty());
    }

    #[test]
    fn sse_parser_frees_a_buffer_grown_by_one_huge_event() {
        let mut parser = SseParser::default();
        let huge = vec![b'a'; super::SSE_BUFFER_RETAIN_BYTES + 10];
        assert!(parser.push(b"data: ").is_empty());
        assert!(parser.push(&huge).is_empty());
        let items = parser.push(b"\n");
        assert_eq!(items.len(), 1);
        assert_eq!(parser.pending.capacity(), 0);
    }

    #[test]
    fn streamed_reply_collects_text_reasoning_tool_calls_and_usage() {
        let mut reply = StreamedReply::default();
        let chunks = [
            json!({"choices":[{"delta":{"reasoning":"Let me look."}}]}),
            json!({"choices":[{"delta":{"content":"Reading "}}]}),
            json!({"choices":[{"delta":{"content":"it.","tool_calls":[{"index":0,"id":"call_1","function":{"name":"read_file","arguments":"{\"file_"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"path\":\"a.rs\"}"}}]}}]}),
            json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":200,"prompt_tokens_details":{"cached_tokens":400}}}),
        ];
        let mut reasoning = String::new();
        for chunk in &chunks {
            match reply.apply(chunk) {
                Ok(delta) => {
                    if let Some(text) = delta.reasoning {
                        reasoning.push_str(&text);
                    }
                }
                Err(err) => panic!("unexpected stream error: {err}"),
            }
        }
        assert_eq!(reasoning, "Let me look.");
        assert_eq!(reply.text, "Reading it.");
        assert_eq!(reply.finish_reason.as_deref(), Some("tool_calls"));
        assert_eq!(reply.tool_calls.len(), 1);
        let Some((_, call)) = reply.tool_calls.first() else {
            panic!("missing tool call");
        };
        assert_eq!(call.id, "call_1");
        assert_eq!(call.name, "read_file");
        assert_eq!(call.arguments, "{\"file_path\":\"a.rs\"}");
        let Some(usage) = reply.usage else {
            panic!("missing usage");
        };
        assert_eq!(usage.cached_tokens, 400);
        // 600 uncached * 0.10 + 400 cached * 0.01 + 200 output * 0.50, per million.
        assert!((usage.cost_usd() - 0.000_164).abs() < 1e-12);
    }

    #[test]
    fn in_stream_errors_surface_their_message() {
        let mut reply = StreamedReply::default();
        match reply.apply(&json!({"error":{"message":"context too long"}})) {
            Err(message) => assert_eq!(message, "context too long"),
            Ok(_) => panic!("expected an error"),
        }
    }

    #[test]
    fn error_detail_prefers_the_json_message() {
        assert_eq!(
            error_detail(r#"{"error":{"message":"temperature must be 1"}}"#).as_deref(),
            Some("temperature must be 1")
        );
        assert_eq!(error_detail("  ").as_deref(), None);
        assert_eq!(error_detail("Bad gateway").as_deref(), Some("Bad gateway"));
    }
}
