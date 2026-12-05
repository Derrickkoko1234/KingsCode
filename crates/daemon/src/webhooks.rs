//! Webhook intake for scheduled tasks: `POST /hooks/scheduled-tasks/{token}` runs the task whose
//! URL token it is.
//!
//! The token in the URL is the credential (stored hashed for lookups). A task may also require
//! an HMAC-SHA256 signature of the raw body. Each request is checked in order (task on, the
//! signature, the filters, the replay key, the coalesce window, the rate limit), recorded as a
//! delivery with its outcome, and, when accepted, starts a run whose prompt is the task's
//! prompt with `{{body.x}}`, `{{headers.x}}`, `{{query.x}}`, `{{body}}`, and `{{request}}` filled
//! in from the request.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use kingscode_protocol::{
    RpcError, ScheduledTask, ScheduledTaskSchedule, ScheduledTaskWebhookSignature,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tracing::warn;

use crate::DaemonState;

/// The URL prefix webhook tokens live under.
pub const WEBHOOK_PATH_PREFIX: &str = "/hooks/scheduled-tasks/";

/// The largest request body accepted.
pub const MAX_WEBHOOK_BODY_BYTES: usize = 1024 * 1024;

/// How much of a body a delivery keeps for its log.
const STORED_BODY_BYTES: usize = 64 * 1024;

/// How much of a body a bot run receives as fenced outside text.
const MAX_BOT_UNTRUSTED_BYTES: usize = 64 * 1024;

/// How many runs one task's webhook may start in an hour.
const MAX_ACCEPTED_PER_HOUR: i64 = 60;

/// The coalesce window when a task names a coalesce key but no window.
const DEFAULT_COALESCE_WINDOW_SECONDS: i64 = 120;

/// Headers never written to the delivery log.
const PRIVATE_HEADERS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];

fn or_empty(text: Option<&str>) -> &str {
    match text {
        Some(text) => text,
        None => "",
    }
}

/// The string at `key` of a JSON object, or `fallback`.
fn str_field<'a>(value: &'a Value, key: &str, fallback: &'a str) -> &'a str {
    match value.get(key).and_then(Value::as_str) {
        Some(text) => text,
        None => fallback,
    }
}

/// A new random URL token (256 bits, hex).
pub fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// The path a token is served at.
pub fn token_path(token: &str) -> String {
    format!("{WEBHOOK_PATH_PREFIX}{token}")
}

/// Gives the task a fresh URL token; the old URL stops working.
pub async fn rotate_token(state: &Arc<DaemonState>, id: &str) -> Result<ScheduledTask, RpcError> {
    let record = match state.store.get_scheduled_task(id).await {
        Ok(record) => record,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    if !matches!(record.schedule, ScheduledTaskSchedule::Webhook { .. }) {
        return Err(RpcError {
            code: "invalid_state".to_string(),
            message: "This task has no webhook to rotate.".to_string(),
        });
    }
    let token = new_token();
    let hash = crate::automation_rpc::webhook_token_hash(&token);
    let path = token_path(&token);
    // Setting a new token keeps the signing secret: rotating the URL is not rotating the secret.
    if let Err(err) = state
        .store
        .set_scheduled_task_webhook_token(id, Some((&hash, &path)))
        .await
    {
        return Err(crate::ws::map_core_error(err));
    }
    match state.store.get_scheduled_task(id).await {
        Ok(updated) => {
            crate::automation_hub::publish_task(&state.automation_hub, &updated.task);
            Ok(updated.task)
        }
        Err(err) => Err(crate::ws::map_core_error(err)),
    }
}

/// Brings a saved task's webhook in line with its schedule: a webhook task gets a URL token if
/// it has none and the signing secret the save asked for; any other task loses its webhook.
/// `secret` is `Some(Some(_))` to set it, `Some(None)` to clear it, `None` to keep it.
pub async fn sync_after_save(
    state: &Arc<DaemonState>,
    id: &str,
    secret: Option<Option<String>>,
) -> Result<ScheduledTask, RpcError> {
    let record = match state.store.get_scheduled_task(id).await {
        Ok(record) => record,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let is_webhook = matches!(record.schedule, ScheduledTaskSchedule::Webhook { .. });
    if !is_webhook {
        if record.webhook_token_hash.is_some()
            && let Err(err) = state.store.set_scheduled_task_webhook_token(id, None).await
        {
            return Err(crate::ws::map_core_error(err));
        }
    } else {
        if record.webhook_token_hash.is_none() {
            let token = new_token();
            let hash = crate::automation_rpc::webhook_token_hash(&token);
            let path = token_path(&token);
            if let Err(err) = state
                .store
                .set_scheduled_task_webhook_token(id, Some((&hash, &path)))
                .await
            {
                return Err(crate::ws::map_core_error(err));
            }
        }
        if let Some(secret) = secret
            && let Err(err) = state
                .store
                .set_scheduled_task_webhook_secret(id, secret.as_deref())
                .await
        {
            return Err(crate::ws::map_core_error(err));
        }
    }
    match state.store.get_scheduled_task(id).await {
        Ok(updated) => Ok(updated.task),
        Err(err) => Err(crate::ws::map_core_error(err)),
    }
}

/// What a save's webhook `signature` field asks for: the stored schedule part (without the
/// secret) and the secret change (`None` keeps the stored secret).
pub struct SignatureChange {
    pub signature: Option<ScheduledTaskWebhookSignature>,
    pub secret: Option<Option<String>>,
}

/// Reads the UI's `signature` (`null` or omitted for the URL token only).
pub fn signature_change(raw: Option<&Value>) -> Result<SignatureChange, String> {
    let Some(raw) = raw.filter(|value| !value.is_null()) else {
        return Ok(SignatureChange {
            signature: None,
            secret: Some(None),
        });
    };
    let text = |key: &str| raw.get(key).and_then(Value::as_str).map(str::trim);
    let Some(header) = text("header").filter(|header| !header.is_empty()) else {
        return Err("A webhook signature needs the header it arrives in.".to_string());
    };
    let encoding = match text("encoding") {
        Some("hex") | None => "hex",
        Some("base64") => "base64",
        Some(other) => {
            return Err(format!(
                "A webhook signature is hex or base64, not \"{other}\"."
            ));
        }
    };
    let prefix = match raw.get("prefix").and_then(Value::as_str) {
        Some(prefix) => prefix.to_string(),
        None => String::new(),
    };
    if raw.get("secretRef").is_some_and(|value| !value.is_null()) && text("secret").is_none() {
        return Err(
            "Paste the webhook secret itself; saved secret references are not supported."
                .to_string(),
        );
    }
    let secret = text("secret")
        .filter(|secret| !secret.is_empty())
        .map(|secret| Some(secret.to_string()));
    Ok(SignatureChange {
        signature: Some(ScheduledTaskWebhookSignature {
            header: header.to_ascii_lowercase(),
            encoding: encoding.to_string(),
            prefix,
        }),
        secret,
    })
}

// ---- Intake ------------------------------------------------------------------------------------

/// `POST /hooks/scheduled-tasks/{token}`.
pub async fn webhook_handler(
    State(state): State<Arc<DaemonState>>,
    Path(token): Path<String>,
    method: Method,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let hash = crate::automation_rpc::webhook_token_hash(&token);
    let record = match state.store.scheduled_task_by_webhook_hash(&hash).await {
        Ok(Some(record)) => record,
        Ok(None) => return (StatusCode::NOT_FOUND, "Unknown webhook").into_response(),
        Err(err) => {
            warn!(error = %err, "could not look up a webhook token");
            return (StatusCode::INTERNAL_SERVER_ERROR, "Webhook lookup failed").into_response();
        }
    };
    let request = WebhookRequest::new(&method, raw_query.as_deref(), &headers, &body);
    let decision = decide(&state, &record, &request, &body).await;

    let (stored_body, truncated) = clip(&request.body_text, STORED_BODY_BYTES);
    let delivery_id = match state
        .store
        .record_webhook_delivery(
            &record.task.id,
            method.as_str(),
            request.content_type.as_deref(),
            match i64::try_from(body.len()) {
                Ok(len) => len,
                Err(_) => i64::MAX,
            },
            decision.outcome,
            decision.signature_verified,
            &decision.missing_fields,
            decision.error.as_deref(),
            or_empty(raw_query.as_deref()),
            &request.logged_headers,
            stored_body,
            truncated,
            decision.prompt.as_deref(),
            decision.replay_key.as_deref(),
            decision.coalesce_key.as_deref(),
        )
        .await
    {
        Ok(id) => Some(id),
        Err(err) => {
            warn!(task_id = %record.task.id, error = %err, "could not record a webhook delivery");
            None
        }
    };

    if let Some(claim) = decision.claim {
        let daemon = Arc::clone(&state);
        tokio::spawn(async move {
            crate::scheduler::run_claimed_task(daemon, claim).await;
        });
    }
    if let Ok(updated) = state.store.get_scheduled_task(&record.task.id).await {
        crate::automation_hub::publish_task(&state.automation_hub, &updated.task);
    }

    let status = match decision.outcome {
        "accepted" => StatusCode::ACCEPTED,
        "duplicate" | "coalesced" | "filtered" => StatusCode::OK,
        "rejected_signature" => StatusCode::UNAUTHORIZED,
        "disabled" => StatusCode::CONFLICT,
        "rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::SERVICE_UNAVAILABLE,
    };
    let mut payload = json!({ "outcome": decision.outcome, "deliveryId": delivery_id });
    if let Some(error) = decision.error
        && let Some(object) = payload.as_object_mut()
    {
        object.insert("error".to_string(), Value::String(error));
    }
    (status, axum::Json(payload)).into_response()
}

/// One request, in the shapes templates and filters read.
struct WebhookRequest {
    content_type: Option<String>,
    body_text: String,
    /// `{ body, headers, query }` for filters and templates.
    context: Value,
    /// `{ method, headers, query, body }` for `{{request}}`.
    whole: Value,
    logged_headers: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
}

impl WebhookRequest {
    fn new(method: &Method, raw_query: Option<&str>, headers: &HeaderMap, body: &[u8]) -> Self {
        let mut all = BTreeMap::new();
        for (name, value) in headers {
            if let Ok(value) = value.to_str() {
                all.insert(name.as_str().to_ascii_lowercase(), value.to_string());
            }
        }
        let logged_headers: BTreeMap<String, String> = all
            .iter()
            .filter(|(name, _)| !PRIVATE_HEADERS.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let query: serde_json::Map<String, Value> = match raw_query {
            Some(raw) => url::form_urlencoded::parse(raw.as_bytes())
                .map(|(key, value)| (key.into_owned(), Value::String(value.into_owned())))
                .collect(),
            None => serde_json::Map::new(),
        };
        let body_text = String::from_utf8_lossy(body).into_owned();
        let body_value = match serde_json::from_slice::<Value>(body) {
            Ok(value) => value,
            Err(_) => Value::String(body_text.clone()),
        };
        let header_value = json!(logged_headers);
        let context = json!({
            "body": body_value,
            "headers": header_value,
            "query": Value::Object(query.clone()),
        });
        let whole = json!({
            "method": method.as_str(),
            "headers": header_value,
            "query": Value::Object(query),
            "body": body_value,
        });
        Self {
            content_type: all.get("content-type").cloned(),
            body_text,
            context,
            whole,
            logged_headers,
            headers: all,
        }
    }
}

/// What to record and do for one request.
struct Decision {
    outcome: &'static str,
    signature_verified: bool,
    missing_fields: Vec<String>,
    error: Option<String>,
    prompt: Option<String>,
    replay_key: Option<String>,
    coalesce_key: Option<String>,
    claim: Option<kingscode_core::ScheduledTaskClaim>,
}

impl Decision {
    fn new(outcome: &'static str) -> Self {
        Self {
            outcome,
            signature_verified: false,
            missing_fields: Vec::new(),
            error: None,
            prompt: None,
            replay_key: None,
            coalesce_key: None,
            claim: None,
        }
    }
}

async fn decide(
    state: &Arc<DaemonState>,
    record: &kingscode_core::ScheduledTaskRecord,
    request: &WebhookRequest,
    body: &[u8],
) -> Decision {
    let task_id = record.task.id.as_str();
    let ScheduledTaskSchedule::Webhook {
        signature,
        dedupe,
        filters,
        ..
    } = &record.schedule
    else {
        return Decision::new("disabled");
    };
    if !record.task.enabled {
        return Decision::new("disabled");
    }

    let mut decision = Decision::new("accepted");
    if let Some(signature) = signature {
        let verified = match record.webhook_secret.as_deref() {
            Some(secret) => signature_matches(signature, secret, body, &request.headers),
            None => false,
        };
        if !verified {
            let mut rejected = Decision::new("rejected_signature");
            rejected.error = Some(format!(
                "the {} header is missing or does not match the body's signature",
                signature.header
            ));
            return rejected;
        }
        decision.signature_verified = true;
    }

    if let Some(filters) = filters.as_ref().and_then(Value::as_array) {
        for filter in filters {
            if !filter_passes(filter, &request.context) {
                decision.outcome = "filtered";
                decision.error = Some(format!("filter did not match: {}", describe_filter(filter)));
                return decision;
            }
        }
    }

    let text = |key: &str| {
        dedupe
            .as_ref()
            .and_then(|dedupe| dedupe.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    if let Some(template) = text("replayKey") {
        let key = render(&template, request).text;
        match state.store.webhook_replay_seen(task_id, &key).await {
            Ok(true) => {
                decision.outcome = "duplicate";
                decision.replay_key = Some(key);
                return decision;
            }
            Ok(false) => decision.replay_key = Some(key),
            Err(err) => warn!(task_id, error = %err, "could not check a webhook replay key"),
        }
    }
    if let Some(template) = text("coalesceKey") {
        let key = render(&template, request).text;
        let window_seconds = match dedupe
            .as_ref()
            .and_then(|dedupe| dedupe.get("coalesceWindowSeconds"))
            .and_then(Value::as_i64)
        {
            Some(seconds) => seconds.clamp(10, 3600),
            None => DEFAULT_COALESCE_WINDOW_SECONDS,
        };
        let since = crate::now_ms().saturating_sub(window_seconds.saturating_mul(1000));
        match state
            .store
            .webhook_coalesce_recent(task_id, &key, since)
            .await
        {
            Ok(true) => {
                decision.outcome = "coalesced";
                decision.coalesce_key = Some(key);
                return decision;
            }
            Ok(false) => decision.coalesce_key = Some(key),
            Err(err) => warn!(task_id, error = %err, "could not check a webhook coalesce key"),
        }
    }

    let hour_ago = crate::now_ms().saturating_sub(60 * 60_000);
    match state.store.webhook_accepted_since(task_id, hour_ago).await {
        Ok(count) if count >= MAX_ACCEPTED_PER_HOUR => {
            decision.outcome = "rate_limited";
            decision.error = Some(format!(
                "this webhook started {MAX_ACCEPTED_PER_HOUR} runs in the last hour"
            ));
            return decision;
        }
        Ok(_) => {}
        Err(err) => warn!(task_id, error = %err, "could not count recent webhook runs"),
    }

    // A bot's schedule keeps its own prompt: people's text must never become the bot's
    // instructions, so it travels as fenced outside text and a saved file instead.
    let rendered = match record.bot_id {
        Some(_) => None,
        None => Some(render(&record.prompt, request)),
    };
    match &rendered {
        Some(rendered) => {
            decision.missing_fields = rendered.missing.clone();
            decision.prompt = Some(rendered.text.clone());
        }
        None => decision.prompt = Some(record.prompt.clone()),
    }
    match state.store.claim_manual_scheduled_task_run(task_id).await {
        Ok(Some(mut claim)) => {
            match (rendered, record.bot_id.as_deref()) {
                (Some(rendered), _) => claim.task.prompt = rendered.text,
                (None, Some(bot_id)) => {
                    claim.untrusted_input = Some(
                        clip(&request.body_text, MAX_BOT_UNTRUSTED_BYTES)
                            .0
                            .to_string(),
                    );
                    claim.payload_file =
                        save_webhook_payload(state, bot_id, &claim.run_id, &request.body_text)
                            .await;
                }
                (None, None) => {}
            }
            decision.claim = Some(claim);
        }
        Ok(None) => {
            decision.outcome = "dispatch_failed";
            decision.error = Some("the task's previous run is still going".to_string());
        }
        Err(err) => {
            decision.outcome = "dispatch_failed";
            decision.error = Some(err.to_string());
        }
    }
    decision
}

/// Saves a webhook body under the bot's home `files/` folder so the run can read the whole
/// thing, returning its path. A failure is only logged: the run still gets the truncated body.
async fn save_webhook_payload(
    state: &Arc<DaemonState>,
    bot_id: &str,
    run_id: &str,
    body: &str,
) -> Option<String> {
    let home_root = crate::bot_home::bots_root(state.store.data_dir());
    let bot = match state.store.get_bot(bot_id, &home_root).await {
        Ok(bot) => bot,
        Err(err) => {
            warn!(bot_id, error = %err, "could not read a bot to save its webhook payload");
            return None;
        }
    };
    let home = match crate::bot_home::bot_home_path(state.store.data_dir(), &bot.slug) {
        Ok(home) => home,
        Err(err) => {
            warn!(bot_id, error = %err, "could not find a bot home for its webhook payload");
            return None;
        }
    };
    let files = home.join("files");
    if let Err(err) = tokio::fs::create_dir_all(&files).await {
        warn!(bot_id, error = %err, "could not make a bot's files folder for its webhook payload");
        return None;
    }
    let path = files.join(format!("webhook-{run_id}.txt"));
    if let Err(err) = tokio::fs::write(&path, body).await {
        warn!(bot_id, error = %err, "could not save a bot's webhook payload");
        return None;
    }
    Some(path.to_string_lossy().into_owned())
}

// ---- Signatures --------------------------------------------------------------------------------

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        if let Some(head) = block.get_mut(..digest.len()) {
            head.copy_from_slice(&digest);
        }
    } else if let Some(head) = block.get_mut(..key.len()) {
        head.copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

fn signature_matches(
    signature: &ScheduledTaskWebhookSignature,
    secret: &str,
    body: &[u8],
    headers: &BTreeMap<String, String>,
) -> bool {
    let Some(received) = headers.get(&signature.header.to_ascii_lowercase()) else {
        return false;
    };
    let digest = hmac_sha256(secret.as_bytes(), body);
    let encoded = if signature.encoding == "base64" {
        base64::engine::general_purpose::STANDARD.encode(digest)
    } else {
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let expected = format!("{}{encoded}", signature.prefix);
    let received = received.trim();
    if signature.encoding == "base64" {
        expected.as_bytes().ct_eq(received.as_bytes()).into()
    } else {
        // Hex digests compare without regard to case.
        expected
            .to_ascii_lowercase()
            .as_bytes()
            .ct_eq(received.to_ascii_lowercase().as_bytes())
            .into()
    }
}

// ---- Filters -----------------------------------------------------------------------------------

/// The values at `path` (`body.a.b`, `headers.x-event`, `query.q`); a `[]` segment fans out
/// over an array's items.
fn values_at<'a>(context: &'a Value, path: &str) -> Vec<&'a Value> {
    let mut segments = path.split('.');
    let Some(root) = segments.next() else {
        return Vec::new();
    };
    let lower_keys = root == "headers";
    let mut current: Vec<&Value> = match context.get(root) {
        Some(value) => vec![value],
        None => return Vec::new(),
    };
    for segment in segments {
        let mut next = Vec::new();
        for value in current {
            if segment == "[]" {
                if let Some(items) = value.as_array() {
                    next.extend(items.iter());
                }
                continue;
            }
            let key = if lower_keys {
                segment.to_ascii_lowercase()
            } else {
                segment.to_string()
            };
            match value {
                Value::Object(map) => {
                    if let Some(found) = map.get(&key) {
                        next.push(found);
                    }
                }
                Value::Array(items) => {
                    if let Some(found) =
                        key.parse::<usize>().ok().and_then(|index| items.get(index))
                    {
                        next.push(found);
                    }
                }
                _ => {}
            }
        }
        current = next;
    }
    current
}

/// A value as filters compare it; objects and arrays have no text (only `exists` sees them).
fn compare_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some(String::new()),
        Value::Object(_) | Value::Array(_) => None,
    }
}

fn filter_passes(filter: &Value, context: &Value) -> bool {
    let path = str_field(filter, "path", "");
    let op = str_field(filter, "op", "");
    let found = values_at(context, path);
    let texts: Vec<String> = found
        .iter()
        .filter_map(|value| compare_text(value))
        .collect();
    let wanted = filter.get("value");
    let wanted_text = or_empty(wanted.and_then(Value::as_str));
    match op {
        "exists" => found.iter().any(|value| !value.is_null()),
        "equals" => texts.iter().any(|text| text == wanted_text),
        "notEquals" => !texts.iter().any(|text| text == wanted_text),
        "startsWith" => texts.iter().any(|text| text.starts_with(wanted_text)),
        "in" => {
            let list: Vec<&str> = match wanted.and_then(Value::as_array) {
                Some(items) => items.iter().filter_map(Value::as_str).collect(),
                None => Vec::new(),
            };
            texts.iter().any(|text| list.contains(&text.as_str()))
        }
        // An unknown operator never lets a request through.
        _ => false,
    }
}

fn describe_filter(filter: &Value) -> String {
    let path = str_field(filter, "path", "?");
    let op = str_field(filter, "op", "?");
    match filter.get("value") {
        Some(value) => format!("{path} {op} {value}"),
        None => format!("{path} {op}"),
    }
}

// ---- Templates ---------------------------------------------------------------------------------

struct Rendered {
    text: String,
    missing: Vec<String>,
}

fn template_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Fills `{{body}}`, `{{request}}`, and `{{body.x}}`/`{{headers.x}}`/`{{query.x}}` paths. Other
/// text is left as written; a path the request lacks becomes empty and is reported missing.
fn render(template: &str, request: &WebhookRequest) -> Rendered {
    let mut text = String::with_capacity(template.len());
    let mut missing = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest
            .get(start..)
            .and_then(|tail| tail.find("}}"))
            .map(|end| start + end)
        else {
            break;
        };
        text.push_str(or_empty(rest.get(..start)));
        let name = or_empty(rest.get(start + 2..end)).trim();
        let is_request_path = ["body", "headers", "query"]
            .iter()
            .any(|root| name == *root || name.starts_with(&format!("{root}.")));
        if name == "request" {
            text.push_str(&request.whole.to_string());
        } else if name == "body" {
            text.push_str(&request.body_text);
        } else if is_request_path {
            match values_at(&request.context, name).first() {
                Some(value) => text.push_str(&template_text(value)),
                None => missing.push(name.to_string()),
            }
        } else {
            // Not a request placeholder: keep it as written.
            text.push_str(or_empty(rest.get(start..end + 2)));
        }
        rest = or_empty(rest.get(end + 2..));
    }
    text.push_str(rest);
    Rendered { text, missing }
}

/// The first `max` bytes of `text` on a character boundary, and whether it was cut.
fn clip(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (or_empty(text.get(..end)), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: &str, headers: &[(&str, &str)], query: Option<&str>) -> WebhookRequest {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            if let (Ok(name), Ok(value)) = (
                axum::http::HeaderName::from_bytes(name.as_bytes()),
                axum::http::HeaderValue::from_str(value),
            ) {
                map.insert(name, value);
            }
        }
        WebhookRequest::new(&Method::POST, query, &map, body.as_bytes())
    }

    #[test]
    fn hmac_matches_the_rfc_4231_vector() {
        // RFC 4231, test case 2.
        let digest = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn a_signature_is_checked_with_its_prefix_and_encoding() {
        let body = br#"{"action":"opened"}"#;
        let digest = hmac_sha256(b"s3cret", body);
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        let signature = ScheduledTaskWebhookSignature {
            header: "x-hub-signature-256".to_string(),
            encoding: "hex".to_string(),
            prefix: "sha256=".to_string(),
        };
        let mut headers = BTreeMap::new();
        headers.insert("x-hub-signature-256".to_string(), format!("sha256={hex}"));
        assert!(signature_matches(&signature, "s3cret", body, &headers));
        assert!(!signature_matches(&signature, "wrong", body, &headers));
        headers.insert("x-hub-signature-256".to_string(), "sha256=00".to_string());
        assert!(!signature_matches(&signature, "s3cret", body, &headers));
        assert!(!signature_matches(
            &signature,
            "s3cret",
            body,
            &BTreeMap::new()
        ));

        let base64_signature = ScheduledTaskWebhookSignature {
            header: "x-sig".to_string(),
            encoding: "base64".to_string(),
            prefix: String::new(),
        };
        let mut headers = BTreeMap::new();
        headers.insert(
            "x-sig".to_string(),
            base64::engine::general_purpose::STANDARD.encode(digest),
        );
        assert!(signature_matches(
            &base64_signature,
            "s3cret",
            body,
            &headers
        ));
    }

    #[test]
    fn filters_read_the_body_headers_and_query() {
        let req = request(
            r#"{"action":"closed","labels":[{"name":"bug"},{"name":"ui"}],"pr":{"merged":true}}"#,
            &[("X-GitHub-Event", "pull_request")],
            Some("env=prod"),
        );
        let pass = |filter: Value| filter_passes(&filter, &req.context);
        assert!(pass(
            json!({"path": "body.action", "op": "equals", "value": "closed"})
        ));
        assert!(!pass(
            json!({"path": "body.action", "op": "equals", "value": "opened"})
        ));
        assert!(pass(
            json!({"path": "headers.x-github-event", "op": "equals", "value": "pull_request"})
        ));
        assert!(pass(
            json!({"path": "query.env", "op": "in", "value": ["prod", "staging"]})
        ));
        assert!(pass(
            json!({"path": "body.labels.[].name", "op": "equals", "value": "ui"})
        ));
        assert!(!pass(
            json!({"path": "body.labels.[].name", "op": "notEquals", "value": "bug"})
        ));
        assert!(pass(
            json!({"path": "body.pr.merged", "op": "equals", "value": "true"})
        ));
        assert!(pass(json!({"path": "body.pr", "op": "exists"})));
        assert!(!pass(json!({"path": "body.nope", "op": "exists"})));
        assert!(pass(
            json!({"path": "body.action", "op": "startsWith", "value": "clo"})
        ));
        assert!(!pass(
            json!({"path": "body.action", "op": "bogus", "value": "x"})
        ));
    }

    #[test]
    fn prompts_fill_from_the_request_and_report_what_is_missing() {
        let req = request(
            r#"{"repo":{"name":"kings"}}"#,
            &[("X-Event", "push")],
            Some("ref=main"),
        );
        let rendered = render(
            "Check {{ body.repo.name }} on {{query.ref}} for {{headers.x-event}}; {{body.nope}} {{other}}",
            &req,
        );
        assert_eq!(rendered.text, "Check kings on main for push;  {{other}}");
        assert_eq!(rendered.missing, vec!["body.nope".to_string()]);
        assert_eq!(
            render("{{body}}", &req).text,
            r#"{"repo":{"name":"kings"}}"#
        );
    }

    #[test]
    fn signature_settings_come_from_the_save() {
        let change = match signature_change(Some(&json!({
            "header": "X-Hub-Signature-256", "encoding": "hex", "prefix": "sha256=", "secret": "abc"
        }))) {
            Ok(change) => change,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(
            change.signature.as_ref().map(|s| s.header.as_str()),
            Some("x-hub-signature-256")
        );
        assert_eq!(change.secret, Some(Some("abc".to_string())));
        // No secret given: keep the stored one.
        let keep = match signature_change(Some(&json!({"header": "x-sig", "encoding": "base64"}))) {
            Ok(change) => change,
            Err(err) => panic!("{err}"),
        };
        assert_eq!(keep.secret, None);
        // No signature: the URL token only, and the secret goes.
        let none = match signature_change(None) {
            Ok(change) => change,
            Err(err) => panic!("{err}"),
        };
        assert!(none.signature.is_none());
        assert_eq!(none.secret, Some(None));
        assert!(signature_change(Some(&json!({"encoding": "hex"}))).is_err());
    }
}
