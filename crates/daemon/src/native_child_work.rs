//! Reads provider-native subagent transcripts on disk for `thread.native_child_work`.
//!
//! Antigravity CLI stores every conversation (including subagents spawned by `invoke_subagent`)
//! at `<HOME>/.gemini/antigravity-cli/brain/<conversationId>/.system_generated/logs/transcript.jsonl`.
//! This module discovers child subagent conversations from a thread's durable `invoke_subagent`
//! tool calls (and, when available, its Antigravity parent transcript) and parses their steps
//! into `ThreadNativeChildWorkResult` with strict path validation and size bounds.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use kingscode_core::CoreStore;
use kingscode_protocol::{
    DurableEvent, NativeChildStep, NativeChildToolCall, NativeChildWork,
    ThreadNativeChildWorkParams, ThreadNativeChildWorkResult,
};
use serde::Deserialize;
use serde_json::Value;

/// Maximum number of child conversations returned per call.
const MAX_CHILDREN: usize = 20;
/// Maximum number of transcript steps kept per child (keeps the tail).
const MAX_NATIVE_CHILD_STEPS: usize = 80;
/// Maximum bytes read from a single transcript file (16 MiB).
const MAX_TRANSCRIPT_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum characters kept for a step's text preview.
const MAX_STEP_TEXT_CHARS: usize = 2_000;
/// Maximum characters kept for a single tool call input summary.
const MAX_TOOL_INPUT_CHARS: usize = 400;
/// Maximum characters kept for a child's prompt.
const MAX_PROMPT_CHARS: usize = 2_000;
/// Maximum length of a valid conversation identifier.
const MAX_CONVERSATION_ID_LEN: usize = 128;

#[derive(Debug, Clone)]
struct DiscoveredChild {
    conversation_id: String,
    role: String,
    prompt: String,
}

#[derive(Debug, Deserialize)]
struct AntigravityTranscriptLine {
    #[serde(default)]
    step_index: Option<u32>,
    #[serde(default, rename = "type")]
    step_type: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    tool_calls: Vec<AntigravityToolCall>,
}

#[derive(Debug, Deserialize)]
struct AntigravityToolCall {
    #[serde(default)]
    name: String,
    #[serde(default)]
    args: Value,
}

/// Resolves the default Antigravity CLI brain directory (`<HOME>/.gemini/antigravity-cli/brain`).
pub fn default_antigravity_brain_dir() -> Option<PathBuf> {
    let home = match std::env::var_os("HOME") {
        Some(val) => val,
        None => match std::env::var_os("USERPROFILE") {
            Some(val) => val,
            None => return None,
        },
    };
    Some(
        PathBuf::from(home)
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain"),
    )
}

/// Validates that a conversation id is safe to join as a single directory component.
pub fn is_safe_conversation_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CONVERSATION_ID_LEN {
        return false;
    }
    trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Loads provider-native child work for `params` using the default Antigravity brain directory.
pub async fn read_native_child_work(
    store: &CoreStore,
    params: &ThreadNativeChildWorkParams,
) -> Result<ThreadNativeChildWorkResult, String> {
    let Some(brain_dir) = default_antigravity_brain_dir() else {
        return Ok(ThreadNativeChildWorkResult {
            children: Vec::new(),
        });
    };
    read_native_child_work_from_dir(store, params, &brain_dir).await
}

/// Loads provider-native child work reading transcripts from `brain_dir`.
pub async fn read_native_child_work_from_dir(
    store: &CoreStore,
    params: &ThreadNativeChildWorkParams,
    brain_dir: &Path,
) -> Result<ThreadNativeChildWorkResult, String> {
    let explicit_ids: Vec<String> = match &params.conversation_ids {
        Some(ids) => ids
            .iter()
            .map(|id| id.trim().to_string())
            .filter(|id| is_safe_conversation_id(id))
            .take(MAX_CHILDREN)
            .collect(),
        None => Vec::new(),
    };

    let mut discovered: Vec<DiscoveredChild> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();

    // Always inspect durable tool call events when the thread exists so explicit conversation
    // ids can still pick up their Role and Prompt metadata from the parent's `invoke_subagent` call.
    let mut parent_session_id: Option<String> = None;
    if !params.thread_id.trim().is_empty()
        && let Ok(thread) = store.get_thread(&params.thread_id).await
    {
        parent_session_id = thread.provider_session_id;
        if let Ok(events) = store.list_tool_call_events(&thread.id).await {
            for child in discover_children_from_events(&events) {
                insert_discovered(&mut discovered, &mut by_id, child);
            }
        }
    }

    if let Some(session_id) = parent_session_id.as_deref()
        && is_safe_conversation_id(session_id)
    {
        for child in discover_children_from_parent_transcript(brain_dir, session_id) {
            insert_discovered(&mut discovered, &mut by_id, child);
        }
    }

    let targets: Vec<DiscoveredChild> = if explicit_ids.is_empty() {
        discovered.into_iter().take(MAX_CHILDREN).collect()
    } else {
        let mut selected = Vec::with_capacity(explicit_ids.len());
        let mut seen = HashSet::new();
        for id in explicit_ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            if let Some(&idx) = by_id.get(&id)
                && let Some(meta) = discovered.get(idx)
            {
                selected.push(meta.clone());
            } else {
                selected.push(DiscoveredChild {
                    conversation_id: id,
                    role: String::new(),
                    prompt: String::new(),
                });
            }
        }
        selected
    };

    let brain_dir_owned = brain_dir.to_path_buf();
    let children = match tokio::task::spawn_blocking(move || {
        targets
            .into_iter()
            .map(|target| parse_child_transcript(&brain_dir_owned, target))
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(list) => list,
        Err(err) => return Err(format!("Failed to read native child work: {err}")),
    };

    Ok(ThreadNativeChildWorkResult { children })
}

fn insert_discovered(
    list: &mut Vec<DiscoveredChild>,
    index: &mut HashMap<String, usize>,
    child: DiscoveredChild,
) {
    if !is_safe_conversation_id(&child.conversation_id) {
        return;
    }
    if let Some(&existing_idx) = index.get(&child.conversation_id) {
        if let Some(existing) = list.get_mut(existing_idx) {
            if existing.role.is_empty() && !child.role.is_empty() {
                existing.role = child.role;
            }
            if existing.prompt.is_empty() && !child.prompt.is_empty() {
                existing.prompt = child.prompt;
            }
        }
        return;
    }
    if list.len() >= MAX_CHILDREN {
        return;
    }
    index.insert(child.conversation_id.clone(), list.len());
    list.push(child);
}

#[derive(Default)]
struct CallAccumulator {
    role: String,
    prompt: String,
    conversation_id: Option<String>,
    is_subagent: bool,
}

fn discover_children_from_events(
    events: &[kingscode_protocol::ThreadEventRecord],
) -> Vec<DiscoveredChild> {
    let mut order: Vec<String> = Vec::new();
    let mut calls: HashMap<String, CallAccumulator> = HashMap::new();

    for record in events {
        match &record.event {
            DurableEvent::ToolCallStarted {
                call_id,
                title,
                raw_input,
                ..
            } => {
                if !calls.contains_key(call_id) {
                    order.push(call_id.clone());
                }
                let entry = calls.entry(call_id.clone()).or_default();
                if is_antigravity_subagent_call(title, raw_input) {
                    entry.is_subagent = true;
                    if let Some(role) =
                        extract_string_field(raw_input, &["Role", "role", "TypeName", "typeName"])
                    {
                        entry.role = role;
                    }
                    if let Some(prompt) = extract_string_field(raw_input, &["Prompt", "prompt"]) {
                        entry.prompt = truncate_chars(&prompt, MAX_PROMPT_CHARS);
                    }
                }
            }
            DurableEvent::ToolCallUpdated {
                call_id,
                output,
                raw_output,
                ..
            }
            | DurableEvent::ToolCallFinished {
                call_id,
                output,
                raw_output,
                ..
            } => {
                if let Some(entry) = calls.get_mut(call_id)
                    && entry.is_subagent
                    && entry.conversation_id.is_none()
                {
                    entry.conversation_id =
                        extract_conversation_id(output.as_deref(), raw_output.as_ref());
                }
            }
            _ => {}
        }
    }

    let mut children = Vec::new();
    for call_id in order {
        if let Some(entry) = calls.get(&call_id)
            && entry.is_subagent
            && let Some(conv_id) = &entry.conversation_id
        {
            children.push(DiscoveredChild {
                conversation_id: conv_id.clone(),
                role: entry.role.clone(),
                prompt: entry.prompt.clone(),
            });
        }
    }
    children
}

fn is_antigravity_subagent_call(title: &str, raw_input: &Value) -> bool {
    let lower_title = title.to_ascii_lowercase();
    if lower_title.contains("invoke_subagent") {
        return true;
    }
    let Some(obj) = raw_input.as_object() else {
        return false;
    };
    let has_prompt = obj
        .get("Prompt")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_role_or_type = obj
        .get("Role")
        .or_else(|| obj.get("TypeName"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    has_prompt && has_role_or_type
}

fn extract_string_field(value: &Value, keys: &[&str]) -> Option<String> {
    let Some(obj) = value.as_object() else {
        return None;
    };
    for key in keys {
        if let Some(raw) = obj.get(*key).and_then(Value::as_str) {
            let unquoted = unquote_antigravity_arg(raw);
            let trimmed = unquoted.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Antigravity transcript tool_calls sometimes store JSON-encoded string values like `"\"flash\""`.
fn unquote_antigravity_arg(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"')
        && trimmed.ends_with('"')
        && trimmed.len() >= 2
        && let Ok(decoded) = serde_json::from_str::<String>(trimmed)
    {
        return decoded;
    }
    raw.to_string()
}

/// Extracts a safe Antigravity subagent `conversationId` from tool call output text or raw_output.
pub fn extract_conversation_id(output: Option<&str>, raw_output: Option<&Value>) -> Option<String> {
    if let Some(val) = raw_output
        && let Some(id) = find_conversation_id_in_value(val)
    {
        return Some(id);
    }
    if let Some(text) = output
        && let Some(id) = find_conversation_id_in_text(text)
    {
        return Some(id);
    }
    None
}

fn find_conversation_id_in_value(value: &Value) -> Option<String> {
    match value {
        Value::Object(map) => {
            if let Some(id) = map
                .get("conversationId")
                .or_else(|| map.get("conversation_id"))
                .and_then(Value::as_str)
            {
                let trimmed = id.trim();
                if is_safe_conversation_id(trimmed) {
                    return Some(trimmed.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_conversation_id_in_value(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items {
                if let Some(found) = find_conversation_id_in_value(item) {
                    return Some(found);
                }
            }
            None
        }
        Value::String(text) => find_conversation_id_in_text(text),
        _ => None,
    }
}

fn find_conversation_id_in_text(text: &str) -> Option<String> {
    // Match JSON `"conversationId": "<id>"` inside Antigravity's `Created the following subagent:` output.
    const NEEDLE: &str = "\"conversationId\"";
    let start = match text.find(NEEDLE) {
        Some(pos) => pos,
        None => return None,
    };
    let rest = match text.get(start + NEEDLE.len()..) {
        Some(slice) => slice,
        None => return None,
    };
    let colon = match rest.find(':') {
        Some(pos) => pos,
        None => return None,
    };
    let after_colon = match rest.get(colon + 1..) {
        Some(slice) => slice.trim_start(),
        None => return None,
    };
    let after_quote = match after_colon.strip_prefix('"') {
        Some(slice) => slice,
        None => return None,
    };
    let end_quote = match after_quote.find('"') {
        Some(pos) => pos,
        None => return None,
    };
    let candidate = match after_quote.get(..end_quote) {
        Some(slice) => slice.trim(),
        None => return None,
    };
    if is_safe_conversation_id(candidate) {
        Some(candidate.to_string())
    } else {
        None
    }
}

fn transcript_path(brain_dir: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !is_safe_conversation_id(conversation_id) {
        return None;
    }
    let candidate = brain_dir
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl");
    let meta = match fs::symlink_metadata(&candidate) {
        Ok(m) => m,
        Err(_) => return None,
    };
    if !meta.is_file() {
        return None;
    }
    let canonical_root = match fs::canonicalize(brain_dir) {
        Ok(p) => p,
        Err(_) => return None,
    };
    let canonical_file = match fs::canonicalize(&candidate) {
        Ok(p) => p,
        Err(_) => return None,
    };
    if !canonical_file.starts_with(&canonical_root) {
        return None;
    }
    Some(canonical_file)
}

fn discover_children_from_parent_transcript(
    brain_dir: &Path,
    parent_conversation_id: &str,
) -> Vec<DiscoveredChild> {
    let Some(path) = transcript_path(brain_dir, parent_conversation_id) else {
        return Vec::new();
    };
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let reader = BufReader::new(file.take(MAX_TRANSCRIPT_BYTES));
    let mut pending_meta: VecDeque<(String, String)> = VecDeque::new();
    let mut children = Vec::new();

    for line_res in reader.lines() {
        let Ok(line) = line_res else {
            break;
        };
        if !line.contains("invoke_subagent") && !line.contains("conversationId") {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<AntigravityTranscriptLine>(&line) else {
            continue;
        };
        for call in &parsed.tool_calls {
            if call.name == "invoke_subagent" {
                let role = match extract_string_field(&call.args, &["Role", "TypeName"]) {
                    Some(r) => r,
                    None => String::new(),
                };
                let prompt = match extract_string_field(&call.args, &["Prompt"]) {
                    Some(p) => truncate_chars(&p, MAX_PROMPT_CHARS),
                    None => String::new(),
                };
                pending_meta.push_back((role, prompt));
            }
        }
        if let Some(content) = parsed.content.as_deref()
            && let Some(conv_id) = find_conversation_id_in_text(content)
        {
            let (role, prompt) = match pending_meta.pop_front() {
                Some(pair) => pair,
                None => (String::new(), String::new()),
            };
            children.push(DiscoveredChild {
                conversation_id: conv_id,
                role,
                prompt,
            });
        }
    }
    children
}

fn parse_child_transcript(brain_dir: &Path, mut target: DiscoveredChild) -> NativeChildWork {
    let Some(path) = transcript_path(brain_dir, &target.conversation_id) else {
        return NativeChildWork {
            conversation_id: target.conversation_id,
            role: target.role,
            prompt: target.prompt,
            model: None,
            steps: None,
            truncated: false,
        };
    };

    let file = match File::open(&path) {
        Ok(f) => f,
        Err(_) => {
            return NativeChildWork {
                conversation_id: target.conversation_id,
                role: target.role,
                prompt: target.prompt,
                model: None,
                steps: None,
                truncated: false,
            };
        }
    };

    let mut reader = BufReader::new(file.take(MAX_TRANSCRIPT_BYTES));
    let mut ring: VecDeque<NativeChildStep> = VecDeque::with_capacity(MAX_NATIVE_CHILD_STEPS + 1);
    let mut truncated = false;
    let mut latest_model: Option<String> = None;
    let mut fallback_index: u32 = 0;
    let mut line_buf = String::new();

    loop {
        line_buf.clear();
        let bytes_read = match reader.read_line(&mut line_buf) {
            Ok(n) => n,
            Err(_) => break,
        };
        if bytes_read == 0 {
            break;
        }
        let Ok(parsed) = serde_json::from_str::<AntigravityTranscriptLine>(&line_buf) else {
            continue;
        };
        let index = match parsed.step_index {
            Some(idx) => idx,
            None => fallback_index,
        };
        fallback_index = fallback_index.saturating_add(1);

        if let Some(model) = parsed.model.as_deref() {
            let trimmed = model.trim();
            if !trimmed.is_empty() {
                latest_model = Some(trimmed.to_string());
            }
        }

        let step_type = match parsed.step_type {
            Some(ref t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => "STEP".to_string(),
        };

        // Populate prompt from the opening user/system message when called with explicit ids.
        if index == 0
            && target.prompt.is_empty()
            && let Some(content) = parsed.content.as_deref()
        {
            let extracted = extract_prompt_from_opening_step(content);
            if !extracted.is_empty() {
                target.prompt = truncate_chars(&extracted, MAX_PROMPT_CHARS);
            }
        }

        let tool_calls: Vec<NativeChildToolCall> = parsed
            .tool_calls
            .into_iter()
            .filter(|tc| !tc.name.trim().is_empty())
            .map(|tc| NativeChildToolCall {
                name: tc.name,
                input: summarize_tool_args(&tc.args),
            })
            .collect();

        let text_raw = parsed
            .content
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                parsed
                    .thinking
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        let text = text_raw.map(|s| truncate_chars(s, MAX_STEP_TEXT_CHARS));

        if ring.len() >= MAX_NATIVE_CHILD_STEPS {
            ring.pop_front();
            truncated = true;
        }
        ring.push_back(NativeChildStep {
            index,
            r#type: step_type,
            status: parsed.status.filter(|s| !s.trim().is_empty()),
            text,
            tool_calls,
        });
    }

    let steps: Vec<NativeChildStep> = ring.into_iter().collect();
    NativeChildWork {
        conversation_id: target.conversation_id,
        role: target.role,
        prompt: target.prompt,
        model: latest_model,
        steps: if steps.is_empty() { None } else { Some(steps) },
        truncated,
    }
}

fn extract_prompt_from_opening_step(content: &str) -> String {
    if let Some(pos) = content.find("content=")
        && let Some(rest) = content.get(pos + "content=".len()..)
    {
        let stripped = match rest.find("</SYSTEM_MESSAGE>") {
            Some(end) => match rest.get(..end) {
                Some(slice) => slice,
                None => rest,
            },
            None => rest,
        };
        return stripped.trim().to_string();
    }
    content.trim().to_string()
}

fn summarize_tool_args(args: &Value) -> String {
    match args {
        Value::Null => String::new(),
        Value::String(s) => truncate_chars(&unquote_antigravity_arg(s), MAX_TOOL_INPUT_CHARS),
        Value::Object(map) => {
            if map.is_empty() {
                return String::new();
            }
            let mut parts = Vec::with_capacity(map.len());
            for (k, v) in map {
                let rendered = match v {
                    Value::String(s) => unquote_antigravity_arg(s),
                    other => other.to_string(),
                };
                parts.push(format!("{k}={rendered}"));
            }
            truncate_chars(&parts.join(" "), MAX_TOOL_INPUT_CHARS)
        }
        other => truncate_chars(&other.to_string(), MAX_TOOL_INPUT_CHARS),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn conversation_id_validation_blocks_path_traversal() {
        assert!(is_safe_conversation_id(
            "13068a30-3598-413d-9b4d-c13cca10068e"
        ));
        assert!(is_safe_conversation_id("conv_123"));
        assert!(!is_safe_conversation_id(""));
        assert!(!is_safe_conversation_id("../secret"));
        assert!(!is_safe_conversation_id("a/b"));
        assert!(!is_safe_conversation_id("a\\b"));
        assert!(!is_safe_conversation_id(".."));
    }

    #[test]
    fn extracts_conversation_id_from_antigravity_output() {
        let sample = "Created the following subagent:\n{\n  \"conversationId\": \"13068a30-3598-413d-9b4d-c13cca10068e\",\n  \"logAbsoluteUri\": \"file:///tmp/x\"\n}";
        assert_eq!(
            extract_conversation_id(Some(sample), None).as_deref(),
            Some("13068a30-3598-413d-9b4d-c13cca10068e")
        );
    }

    #[test]
    fn parses_child_transcript_and_truncates_old_steps() {
        let dir = match TempDir::new() {
            Ok(d) => d,
            Err(err) => panic!("tempdir: {err}"),
        };
        let conv_id = "13068a30-3598-413d-9b4d-c13cca10068e";
        let logs_dir = dir
            .path()
            .join(conv_id)
            .join(".system_generated")
            .join("logs");
        if let Err(err) = fs::create_dir_all(&logs_dir) {
            panic!("mkdir: {err}");
        }
        let transcript_file = logs_dir.join("transcript.jsonl");
        let mut file = match File::create(&transcript_file) {
            Ok(f) => f,
            Err(err) => panic!("create: {err}"),
        };
        let opening = r#"{"step_index":0,"source":"SYSTEM","type":"SYSTEM_MESSAGE","status":"DONE","content":"<SYSTEM_MESSAGE>\n[Message] sender=parent content=Inspect contracts\n</SYSTEM_MESSAGE>"}"#;
        if let Err(err) = writeln!(file, "{opening}") {
            panic!("write: {err}");
        }
        for i in 1..=(MAX_NATIVE_CHILD_STEPS + 5) {
            let line = format!(
                r#"{{"step_index":{i},"type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-flash","content":"Step {i}","tool_calls":[{{"name":"read_file","args":{{"Path":"\"/tmp/a.ts\""}}}}]}}"#
            );
            if let Err(err) = writeln!(file, "{line}") {
                panic!("write: {err}");
            }
        }
        let parsed = parse_child_transcript(
            dir.path(),
            DiscoveredChild {
                conversation_id: conv_id.to_string(),
                role: "Researcher".to_string(),
                prompt: String::new(),
            },
        );
        assert_eq!(parsed.role, "Researcher");
        assert_eq!(parsed.prompt, "Inspect contracts");
        assert_eq!(parsed.model.as_deref(), Some("gemini-4-flash"));
        assert!(parsed.truncated);
        let steps = match parsed.steps {
            Some(s) => s,
            None => panic!("expected steps"),
        };
        assert_eq!(steps.len(), MAX_NATIVE_CHILD_STEPS);
        assert_eq!(steps.first().map(|s| s.index), Some(6));
        assert_eq!(
            steps
                .first()
                .and_then(|s| s.tool_calls.first())
                .map(|tc| tc.input.as_str()),
            Some("Path=/tmp/a.ts")
        );
    }
}
