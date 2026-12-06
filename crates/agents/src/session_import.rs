//! Finding and reading conversations the Claude Code and Codex CLIs recorded outside KingsCode,
//! so a project can import them as threads (`agent_sessions.scan` / `agent_sessions.import`).
//!
//! Claude Code keeps one JSONL transcript per session in `~/.claude/projects/<dir>/<id>.jsonl`;
//! Codex keeps rollouts in `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`. Sessions KingsCode
//! itself ran (Claude's `sdk-*` entrypoints, Codex's `KingsCode` originator) are skipped: those
//! are already threads.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use kingscode_core::session_import::{ImportedItem, ImportedToolCall, ImportedTurn};
use serde_json::{Value, json};

use crate::claude::{claude_tool_kind, tool_title};
use crate::tool_output::truncate_middle;

/// Newest transcripts considered per agent; older ones are left out of a scan.
const MAX_FILES_PER_SOURCE: usize = 4_000;
/// Bytes read from the start of a transcript to identify its session and workspace.
const MAX_HEAD_BYTES: u64 = 2 * 1024 * 1024;
/// Largest transcript imported; bigger files are skipped rather than loaded into memory.
const MAX_SESSION_BYTES: u64 = 256 * 1024 * 1024;
/// Tool output kept per imported call.
const MAX_IMPORTED_TOOL_OUTPUT_BYTES: usize = 32 * 1024;
/// Longest thread title taken from a session's first prompt.
const MAX_TITLE_CHARS: usize = 80;

/// Which agent CLI recorded a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SessionSource {
    Claude,
    Codex,
}

impl SessionSource {
    /// The source name the web client's agent session contract uses.
    pub fn contract_name(self) -> &'static str {
        match self {
            Self::Claude => "claudeAgent",
            Self::Codex => "codex",
        }
    }
}

/// A recorded session found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredSession {
    pub source: SessionSource,
    pub session_id: String,
    pub path: PathBuf,
    /// The workspace the session ran in, without a trailing separator.
    pub cwd: String,
    pub modified_ms: Option<i64>,
}

/// A recorded session read for import.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSession {
    pub title: String,
    pub turns: Vec<ImportedTurn>,
}

/// Where the agent CLIs keep their transcripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRoots {
    /// `~/.claude/projects` (or `$CLAUDE_CONFIG_DIR/projects`).
    pub claude_projects: Option<PathBuf>,
    /// `~/.codex/sessions` (or `$CODEX_HOME/sessions`).
    pub codex_sessions: Option<PathBuf>,
}

impl SessionRoots {
    /// The roots for this user, from `CLAUDE_CONFIG_DIR`, `CODEX_HOME` and the home directory.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let claude_dir = match std::env::var_os("CLAUDE_CONFIG_DIR") {
            Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
            _ => home.as_ref().map(|home| home.join(".claude")),
        };
        let codex_dir = match std::env::var_os("CODEX_HOME") {
            Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
            _ => home.as_ref().map(|home| home.join(".codex")),
        };
        Self {
            claude_projects: claude_dir.map(|dir| dir.join("projects")),
            codex_sessions: codex_dir.map(|dir| dir.join("sessions")),
        }
    }
}

/// Every importable session under `roots`, newest first. Unreadable files are skipped.
pub fn discover_sessions(roots: &SessionRoots) -> Vec<DiscoveredSession> {
    let mut sessions = Vec::new();
    if let Some(root) = roots.claude_projects.as_deref() {
        for (path, modified_ms) in newest(claude_transcript_files(root)) {
            if let Some((session_id, cwd)) = read_claude_head(&path) {
                sessions.push(DiscoveredSession {
                    source: SessionSource::Claude,
                    session_id,
                    path,
                    cwd,
                    modified_ms,
                });
            }
        }
    }
    if let Some(root) = roots.codex_sessions.as_deref() {
        let mut files = Vec::new();
        collect_codex_rollouts(root, 0, &mut files);
        for (path, modified_ms) in newest(files) {
            if let Some((session_id, cwd)) = read_codex_head(&path) {
                sessions.push(DiscoveredSession {
                    source: SessionSource::Codex,
                    session_id,
                    path,
                    cwd,
                    modified_ms,
                });
            }
        }
    }
    sessions.sort_by_key(|session| std::cmp::Reverse(session.modified_ms));
    sessions
}

/// Reads a discovered session's turns. `None` when the file cannot be read, is too large, or
/// holds no user prompt.
pub fn parse_session(session: &DiscoveredSession) -> Option<ParsedSession> {
    let size = match fs::metadata(&session.path) {
        Ok(metadata) => metadata.len(),
        Err(_) => return None,
    };
    if size > MAX_SESSION_BYTES {
        return None;
    }
    let file = match fs::File::open(&session.path) {
        Ok(file) => file,
        Err(_) => return None,
    };
    let records = BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok());
    let (turns, summary) = match session.source {
        SessionSource::Claude => parse_claude_records(records),
        SessionSource::Codex => (parse_codex_records(records), None),
    };
    let first_prompt = turns.first().map(|turn| turn.user_text.clone());
    let title = match summary.or(first_prompt) {
        Some(text) => title_from(&text),
        None => return None,
    };
    Some(ParsedSession { title, turns })
}

/// `path` with any trailing separators removed, for comparing workspaces.
pub fn normalize_workspace_path(path: &str) -> String {
    let trimmed = path.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() {
        trimmed.to_string()
    } else {
        stripped.to_string()
    }
}

fn modified_ms(path: &Path) -> Option<i64> {
    let modified = match fs::metadata(path).and_then(|metadata| metadata.modified()) {
        Ok(modified) => modified,
        Err(_) => return None,
    };
    match modified.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_millis()).ok(),
        Err(_) => None,
    }
}

/// The newest `MAX_FILES_PER_SOURCE` of `files`, with their modification times.
fn newest(files: Vec<PathBuf>) -> Vec<(PathBuf, Option<i64>)> {
    let mut dated: Vec<(PathBuf, Option<i64>)> = files
        .into_iter()
        .map(|path| {
            let modified = modified_ms(&path);
            (path, modified)
        })
        .collect();
    dated.sort_by_key(|(_, modified)| std::cmp::Reverse(*modified));
    dated.truncate(MAX_FILES_PER_SOURCE);
    dated
}

/// `<root>/<project dir>/<session>.jsonl`; subagent transcripts in deeper folders are skipped.
fn claude_transcript_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let Ok(projects) = fs::read_dir(root) else {
        return files;
    };
    for project in projects.flatten() {
        let Ok(file_type) = project.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(project.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
            if is_file && path.extension().is_some_and(|ext| ext == "jsonl") {
                files.push(path);
            }
        }
    }
    files
}

/// Rollouts under `dir`, at most three folders deep (`YYYY/MM/DD`).
fn collect_codex_rollouts(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            if depth < 3 {
                collect_codex_rollouts(&path, depth + 1, files);
            }
            continue;
        }
        let is_rollout = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"));
        if file_type.is_file() && is_rollout {
            files.push(path);
        }
    }
}

/// Records from the first `MAX_HEAD_BYTES` of a transcript.
fn head_records(path: &Path) -> Vec<Value> {
    let Ok(file) = fs::File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(std::io::Read::take(file, MAX_HEAD_BYTES));
    reader
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .collect()
}

/// `(session id, cwd)` of a Claude transcript the user started in the CLI and prompted at least
/// once; `None` for sessions an SDK client (KingsCode included) ran.
fn read_claude_head(path: &Path) -> Option<(String, String)> {
    let mut session: Option<(String, String)> = None;
    for record in head_records(path) {
        if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if let Some(entrypoint) = str_field(&record, "entrypoint")
            && entrypoint.starts_with("sdk")
        {
            return None;
        }
        if session.is_none()
            && let (Some(id), Some(cwd)) =
                (str_field(&record, "sessionId"), str_field(&record, "cwd"))
            && !id.trim().is_empty()
            && !cwd.trim().is_empty()
        {
            session = Some((id.trim().to_string(), normalize_workspace_path(cwd)));
        }
        if session.is_some() && claude_prompt_text(&record).is_some() {
            return session;
        }
    }
    None
}

/// `(session id, cwd)` of an interactive Codex rollout; `None` for `codex exec` runs, subagent
/// threads and rollouts KingsCode recorded.
fn read_codex_head(path: &Path) -> Option<(String, String)> {
    let Ok(file) = fs::File::open(path) else {
        return None;
    };
    let mut first_line = String::new();
    let mut reader = BufReader::new(std::io::Read::take(file, MAX_HEAD_BYTES));
    if reader.read_line(&mut first_line).is_err() {
        return None;
    }
    let Ok(record) = serde_json::from_str::<Value>(&first_line) else {
        return None;
    };
    if str_field(&record, "type") != Some("session_meta") {
        return None;
    }
    let Some(payload) = record.get("payload") else {
        return None;
    };
    let originator = or(str_field(payload, "originator"), "");
    if originator.to_ascii_lowercase().contains("kingscode") {
        return None;
    }
    match payload.get("source") {
        Some(Value::String(source)) if source == "exec" || source == "mcp" => return None,
        Some(Value::Object(_)) => return None,
        _ => {}
    }
    let id = str_field(payload, "id")
        .map(str::trim)
        .filter(|id| !id.is_empty());
    let cwd = str_field(payload, "cwd")
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty());
    match (id, cwd) {
        (Some(id), Some(cwd)) => Some((id.to_string(), normalize_workspace_path(cwd))),
        _ => None,
    }
}

/// `value`, or `fallback` when it is missing.
fn or<'a>(value: Option<&'a str>, fallback: &'a str) -> &'a str {
    match value {
        Some(value) => value,
        None => fallback,
    }
}

fn value_or_null(value: Option<&Value>) -> Value {
    match value {
        Some(value) => value.clone(),
        None => Value::Null,
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn timestamp_ms(record: &Value) -> Option<i64> {
    let Some(text) = str_field(record, "timestamp") else {
        return None;
    };
    match text.parse::<jiff::Timestamp>() {
        Ok(timestamp) => Some(timestamp.as_millisecond()),
        Err(_) => None,
    }
}

/// First line of `text`, cut to `MAX_TITLE_CHARS`.
fn title_from(text: &str) -> String {
    let line = or(
        text.lines().map(str::trim).find(|line| !line.is_empty()),
        "",
    );
    let mut title: String = line.chars().take(MAX_TITLE_CHARS).collect();
    if line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    if title.is_empty() {
        "Imported session".to_string()
    } else {
        title
    }
}

fn capped_output(text: String) -> Option<String> {
    if text.trim().is_empty() {
        None
    } else {
        Some(truncate_middle(text, MAX_IMPORTED_TOOL_OUTPUT_BYTES))
    }
}

/// Joined `text` of an array of content blocks, or the string itself.
fn content_text(content: Option<&Value>) -> Option<String> {
    match content {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Array(blocks)) => {
            let parts: Vec<&str> = blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join("\n"))
            }
        }
        _ => None,
    }
}

/// Builds turns from records, one turn per user prompt.
#[derive(Default)]
struct TurnBuilder {
    turns: Vec<ImportedTurn>,
    current: Option<ImportedTurn>,
    /// Index of each open tool call in the current turn's items.
    tool_positions: HashMap<String, usize>,
    last_ms: i64,
}

impl TurnBuilder {
    fn note_time(&mut self, at_ms: Option<i64>) {
        if let Some(at_ms) = at_ms {
            self.last_ms = self.last_ms.max(at_ms);
            if let Some(turn) = self.current.as_mut() {
                turn.finished_at_ms = turn.finished_at_ms.max(at_ms);
            }
        }
    }

    fn start(&mut self, text: String, at_ms: Option<i64>) {
        self.finish();
        let started = match at_ms {
            Some(at_ms) => at_ms,
            None => self.last_ms,
        };
        self.current = Some(ImportedTurn {
            started_at_ms: started,
            finished_at_ms: started,
            user_text: text,
            items: Vec::new(),
            interrupted: false,
        });
        self.note_time(at_ms);
    }

    fn finish(&mut self) {
        if let Some(turn) = self.current.take() {
            self.turns.push(turn);
        }
        self.tool_positions.clear();
    }

    fn push(&mut self, item: ImportedItem) {
        let Some(turn) = self.current.as_mut() else {
            return;
        };
        match item {
            ImportedItem::Assistant(ref text) | ImportedItem::Thinking(ref text)
                if text.trim().is_empty() => {}
            ImportedItem::Tool(call) => {
                self.tool_positions
                    .insert(call.call_id.clone(), turn.items.len());
                turn.items.push(ImportedItem::Tool(call));
            }
            other => turn.items.push(other),
        }
    }

    fn finish_tool(&mut self, call_id: &str, output: Option<String>, failed: bool) {
        let (Some(turn), Some(position)) =
            (self.current.as_mut(), self.tool_positions.get(call_id))
        else {
            return;
        };
        if let Some(ImportedItem::Tool(call)) = turn.items.get_mut(*position) {
            call.output = output.and_then(capped_output);
            call.failed = failed;
        }
    }

    fn interrupt(&mut self) {
        if let Some(turn) = self.current.as_mut() {
            turn.interrupted = true;
        }
    }

    fn into_turns(mut self) -> Vec<ImportedTurn> {
        self.finish();
        self.turns
    }
}

/// The prompt a Claude `user` record holds, or `None` for tool results, meta records and local
/// command output.
fn claude_prompt_text(record: &Value) -> Option<String> {
    if str_field(record, "type") != Some("user")
        || record.get("isMeta").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let Some(content) = record.pointer("/message/content") else {
        return None;
    };
    if let Value::Array(blocks) = content
        && blocks
            .iter()
            .any(|block| str_field(block, "type") == Some("tool_result"))
    {
        return None;
    }
    let Some(text) = content_text(Some(content)) else {
        return None;
    };
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("<local-command-")
        || trimmed.starts_with("[Request interrupted by user")
        || trimmed.starts_with("Caveat: The messages below were generated")
    {
        return None;
    }
    if let Some(name) = between(trimmed, "<command-name>", "</command-name>") {
        let args = or(between(trimmed, "<command-args>", "</command-args>"), "");
        let command = format!("{} {}", name.trim(), args.trim());
        return Some(command.trim().to_string());
    }
    Some(trimmed.to_string())
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    match text.split_once(open) {
        Some((_, rest)) => rest.split_once(close).map(|(inner, _)| inner),
        None => None,
    }
}

/// Turns of a Claude Code transcript and its stored summary title, if any.
fn parse_claude_records(
    records: impl Iterator<Item = Value>,
) -> (Vec<ImportedTurn>, Option<String>) {
    let mut builder = TurnBuilder::default();
    let mut summary: Option<String> = None;
    for record in records {
        if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let at_ms = timestamp_ms(&record);
        match str_field(&record, "type") {
            Some("summary") => {
                if summary.is_none() {
                    summary = str_field(&record, "summary")
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_string);
                }
            }
            Some("user") => {
                if let Some(text) = claude_prompt_text(&record) {
                    builder.start(text, at_ms);
                    continue;
                }
                builder.note_time(at_ms);
                let Some(content) = record.pointer("/message/content") else {
                    continue;
                };
                if content_text(Some(content))
                    .is_some_and(|text| text.trim().starts_with("[Request interrupted by user"))
                {
                    builder.interrupt();
                }
                let Some(blocks) = content.as_array() else {
                    continue;
                };
                for block in blocks {
                    if str_field(block, "type") != Some("tool_result") {
                        continue;
                    }
                    let Some(call_id) = str_field(block, "tool_use_id") else {
                        continue;
                    };
                    let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                    builder.finish_tool(call_id, content_text(block.get("content")), failed);
                }
            }
            Some("assistant") => {
                builder.note_time(at_ms);
                let Some(blocks) = record.pointer("/message/content").and_then(Value::as_array)
                else {
                    continue;
                };
                for block in blocks {
                    match str_field(block, "type") {
                        Some("text") => {
                            if let Some(text) = str_field(block, "text") {
                                builder.push(ImportedItem::Assistant(text.to_string()));
                            }
                        }
                        Some("thinking") => {
                            if let Some(text) = str_field(block, "thinking") {
                                builder.push(ImportedItem::Thinking(text.to_string()));
                            }
                        }
                        Some("tool_use") => {
                            let Some(call_id) = str_field(block, "id") else {
                                continue;
                            };
                            let name = or(str_field(block, "name"), "tool");
                            let input = match block.get("input") {
                                Some(input) => input.clone(),
                                None => json!({}),
                            };
                            builder.push(ImportedItem::Tool(ImportedToolCall {
                                call_id: call_id.to_string(),
                                title: tool_title(name, &input),
                                tool_kind: claude_tool_kind(name).to_string(),
                                raw_input: input,
                                output: None,
                                failed: false,
                            }));
                        }
                        _ => {}
                    }
                }
            }
            _ => builder.note_time(at_ms),
        }
    }
    (builder.into_turns(), summary)
}

/// The shell command of a Codex command item: the script of `["bash", "-lc", script]`, or the
/// joined argv.
fn codex_command_text(command: Option<&Value>) -> String {
    match command {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => {
            let parts: Vec<&str> = parts.iter().filter_map(Value::as_str).collect();
            match parts.as_slice() {
                [_, flag, script] if flag.starts_with('-') && flag.contains('c') => {
                    (*script).to_string()
                }
                _ => parts.join(" "),
            }
        }
        _ => String::new(),
    }
}

fn codex_tool_kind(name: &str) -> &'static str {
    match name {
        "shell" | "exec_command" | "local_shell" | "container.exec" | "exec" => "execute",
        "apply_patch" => "edit",
        "web_search" => "fetch",
        "view_image" | "read_file" => "read",
        "update_plan" => "think",
        _ => "other",
    }
}

/// A tool call from a legacy `function_call` / `custom_tool_call` response item.
fn codex_function_call(payload: &Value) -> Option<ImportedToolCall> {
    let Some(call_id) = str_field(payload, "call_id").map(str::to_string) else {
        return None;
    };
    let name = or(str_field(payload, "name"), "tool");
    let input = match (payload.get("arguments"), payload.get("input")) {
        (Some(Value::String(arguments)), _) => match serde_json::from_str::<Value>(arguments) {
            Ok(parsed) => parsed,
            Err(_) => Value::String(arguments.clone()),
        },
        (Some(arguments), _) => arguments.clone(),
        (None, Some(input)) => input.clone(),
        (None, None) => Value::Null,
    };
    let kind = codex_tool_kind(name);
    let title = if kind == "execute" {
        let command = codex_command_text(input.get("command").or_else(|| input.get("cmd")));
        if command.is_empty() {
            name.to_string()
        } else {
            command
        }
    } else {
        name.to_string()
    };
    Some(ImportedToolCall {
        call_id,
        title,
        tool_kind: kind.to_string(),
        raw_input: input,
        output: None,
        failed: false,
    })
}

/// A tool call from a rollout `item_completed` item, already finished.
fn codex_completed_item(item: &Value) -> Option<ImportedToolCall> {
    let Some(call_id) = str_field(item, "id").map(str::to_string) else {
        return None;
    };
    let status = or(str_field(item, "status"), "completed");
    let mut failed = matches!(status, "failed" | "declined");
    let Some(item_type) = str_field(item, "type") else {
        return None;
    };
    let (title, kind, input, output) = match item_type {
        "CommandExecution" => {
            let command = codex_command_text(item.get("command"));
            if let Some(code) = item.get("exit_code").and_then(Value::as_i64) {
                failed = failed || code != 0;
            }
            (
                command.clone(),
                "execute",
                json!({ "command": command, "cwd": item.get("cwd") }),
                str_field(item, "aggregated_output").map(str::to_string),
            )
        }
        "FileChange" => {
            let changes = value_or_null(item.get("changes"));
            let paths: Vec<String> = match &changes {
                Value::Object(map) => map.keys().cloned().collect(),
                Value::Array(entries) => entries
                    .iter()
                    .filter_map(|entry| str_field(entry, "path").map(str::to_string))
                    .collect(),
                _ => Vec::new(),
            };
            let title = if paths.is_empty() {
                "Edit files".to_string()
            } else {
                format!("Edit {}", paths.join(", "))
            };
            (title, "edit", json!({ "changes": changes }), None)
        }
        "McpToolCall" => {
            let server = or(str_field(item, "server"), "mcp");
            let tool = or(str_field(item, "tool"), "tool");
            let output = item
                .pointer("/result/content")
                .and_then(|content| content_text(Some(content)));
            (
                format!("mcp__{server}__{tool}"),
                "other",
                value_or_null(item.get("arguments")),
                output,
            )
        }
        "WebSearch" => {
            let query = or(str_field(item, "query"), "");
            (
                format!("Search the web: {query}"),
                "fetch",
                json!({ "query": query }),
                None,
            )
        }
        _ => return None,
    };
    Some(ImportedToolCall {
        call_id,
        title,
        tool_kind: kind.to_string(),
        raw_input: input,
        output: output.and_then(capped_output),
        failed,
    })
}

/// Text of a legacy `function_call_output` output: a string, `{ content }`, or text blocks.
fn codex_call_output(payload: &Value) -> Option<String> {
    match payload.get("output") {
        Some(Value::String(text)) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(object)) => match object.get("output").and_then(Value::as_str) {
                Some(output) => Some(output.to_string()),
                None => Some(text.clone()),
            },
            _ => Some(text.clone()),
        },
        Some(Value::Object(object)) => content_text(object.get("content")),
        Some(other) => content_text(Some(other)),
        None => None,
    }
}

/// Turns of a Codex rollout. Rollouts that record `item_completed` events are read from those;
/// older rollouts from `user_message` / `agent_message` events and response items.
fn parse_codex_records(records: impl Iterator<Item = Value>) -> Vec<ImportedTurn> {
    let records: Vec<Value> = records.collect();
    let has_items = records.iter().any(|record| {
        str_field(record, "type") == Some("event_msg")
            && record.pointer("/payload/type").and_then(Value::as_str) == Some("item_completed")
    });
    let mut builder = TurnBuilder::default();
    for record in &records {
        let at_ms = timestamp_ms(record);
        let Some(payload) = record.get("payload") else {
            continue;
        };
        let record_type = str_field(record, "type");
        let payload_type = str_field(payload, "type");
        match (record_type, payload_type) {
            (Some("event_msg"), Some("turn_aborted")) => {
                builder.note_time(at_ms);
                builder.interrupt();
            }
            (Some("event_msg"), Some("item_completed")) if has_items => {
                let Some(item) = payload.get("item") else {
                    continue;
                };
                match str_field(item, "type") {
                    Some("UserMessage") => match content_text(item.get("content")) {
                        Some(text) if !text.trim().is_empty() => {
                            builder.start(text.trim().to_string(), at_ms);
                        }
                        _ => {}
                    },
                    Some("AgentMessage") => {
                        builder.note_time(at_ms);
                        if let Some(text) = content_text(item.get("content")) {
                            builder.push(ImportedItem::Assistant(text));
                        }
                    }
                    Some("Reasoning") => {
                        builder.note_time(at_ms);
                        if let Some(text) = content_text(item.get("summary_text")).or_else(|| {
                            item.get("summary_text")
                                .and_then(Value::as_array)
                                .map(|parts| {
                                    parts
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                        }) {
                            builder.push(ImportedItem::Thinking(text));
                        }
                    }
                    _ => {
                        builder.note_time(at_ms);
                        if let Some(call) = codex_completed_item(item) {
                            builder.push(ImportedItem::Tool(call));
                        }
                    }
                }
            }
            (Some("event_msg"), Some("user_message")) if !has_items => {
                match str_field(payload, "message") {
                    Some(text) if !text.trim().is_empty() => {
                        builder.start(text.trim().to_string(), at_ms);
                    }
                    _ => {}
                }
            }
            (Some("event_msg"), Some("agent_message")) if !has_items => {
                builder.note_time(at_ms);
                if let Some(text) = str_field(payload, "message") {
                    builder.push(ImportedItem::Assistant(text.to_string()));
                }
            }
            (Some("event_msg"), Some("agent_reasoning")) if !has_items => {
                builder.note_time(at_ms);
                if let Some(text) = str_field(payload, "text") {
                    builder.push(ImportedItem::Thinking(text.to_string()));
                }
            }
            (Some("response_item"), Some("function_call" | "custom_tool_call")) if !has_items => {
                builder.note_time(at_ms);
                if let Some(call) = codex_function_call(payload) {
                    builder.push(ImportedItem::Tool(call));
                }
            }
            (Some("response_item"), Some("local_shell_call")) if !has_items => {
                builder.note_time(at_ms);
                let Some(call_id) = str_field(payload, "call_id") else {
                    continue;
                };
                let command = codex_command_text(payload.pointer("/action/command"));
                builder.push(ImportedItem::Tool(ImportedToolCall {
                    call_id: call_id.to_string(),
                    title: command.clone(),
                    tool_kind: "execute".to_string(),
                    raw_input: json!({ "command": command }),
                    output: None,
                    failed: false,
                }));
            }
            (Some("response_item"), Some("function_call_output" | "custom_tool_call_output"))
                if !has_items =>
            {
                builder.note_time(at_ms);
                if let Some(call_id) = str_field(payload, "call_id") {
                    builder.finish_tool(call_id, codex_call_output(payload), false);
                }
            }
            _ => builder.note_time(at_ms),
        }
    }
    builder.into_turns()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use kingscode_core::session_import::ImportedItem;
    use serde_json::{Value, json};
    use tempfile::tempdir;

    use super::{
        SessionRoots, SessionSource, discover_sessions, normalize_workspace_path,
        parse_claude_records, parse_codex_records, parse_session, title_from,
    };

    fn lines(records: &[Value]) -> String {
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn claude_records(entrypoint: &str) -> Vec<Value> {
        vec![
            json!({"type": "summary", "summary": "Fix the login bug", "leafUuid": "x"}),
            json!({"type": "user", "sessionId": "s-1", "cwd": "/work/app/", "entrypoint": entrypoint,
                   "timestamp": "2026-01-02T03:04:05.000Z", "isSidechain": false,
                   "message": {"role": "user", "content": "Why does login fail?"}}),
            json!({"type": "assistant", "timestamp": "2026-01-02T03:04:06.000Z",
                   "message": {"content": [
                       {"type": "thinking", "thinking": "Look at auth."},
                       {"type": "text", "text": "Let me check."},
                       {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "rg login"}}]}}),
            json!({"type": "user", "timestamp": "2026-01-02T03:04:07.000Z",
                   "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "src/auth.ts:1", "is_error": false}]}}),
            json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "subagent"}]}}),
            json!({"type": "assistant", "timestamp": "2026-01-02T03:04:09.000Z",
                   "message": {"content": [{"type": "text", "text": "The token expired."}]}}),
            json!({"type": "user", "isMeta": true, "message": {"content": "<local-command-caveat>x</local-command-caveat>"}}),
            json!({"type": "user", "timestamp": "2026-01-02T03:05:00.000Z",
                   "message": {"content": "<command-name>/review</command-name><command-args>auth</command-args>"}}),
            json!({"type": "user", "timestamp": "2026-01-02T03:05:03.000Z",
                   "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}}),
        ]
    }

    #[test]
    fn claude_transcript_becomes_turns_with_tools_and_interrupts() {
        let (turns, summary) = parse_claude_records(claude_records("cli").into_iter());
        assert_eq!(summary.as_deref(), Some("Fix the login bug"));
        assert_eq!(turns.len(), 2);
        let Some(first) = turns.first() else {
            panic!("missing first turn");
        };
        assert_eq!(first.user_text, "Why does login fail?");
        assert_eq!(first.started_at_ms, 1_767_323_045_000);
        assert_eq!(first.finished_at_ms, 1_767_323_049_000);
        assert!(!first.interrupted);
        assert_eq!(first.items.len(), 4);
        match first.items.get(2) {
            Some(ImportedItem::Tool(call)) => {
                assert_eq!(call.title, "Bash: rg login");
                assert_eq!(call.tool_kind, "execute");
                assert_eq!(call.output.as_deref(), Some("src/auth.ts:1"));
                assert!(!call.failed);
            }
            other => panic!("expected tool call, got {other:?}"),
        }
        let Some(second) = turns.get(1) else {
            panic!("missing second turn");
        };
        assert_eq!(second.user_text, "/review auth");
        assert!(second.interrupted);
    }

    #[test]
    fn legacy_codex_rollout_becomes_turns() {
        let records = vec![
            json!({"timestamp": "2026-01-02T03:04:05.000Z", "type": "session_meta", "payload": {"id": "c-1", "cwd": "/work/app"}}),
            json!({"timestamp": "2026-01-02T03:04:05.000Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>x</environment_context>"}]}}),
            json!({"timestamp": "2026-01-02T03:04:06.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "List files"}}),
            json!({"timestamp": "2026-01-02T03:04:07.000Z", "type": "response_item", "payload": {"type": "function_call", "name": "shell", "call_id": "c1", "arguments": "{\"command\":[\"bash\",\"-lc\",\"ls -la\"]}"}}),
            json!({"timestamp": "2026-01-02T03:04:08.000Z", "type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "{\"output\":\"a\\nb\",\"metadata\":{}}"}}),
            json!({"timestamp": "2026-01-02T03:04:09.000Z", "type": "event_msg", "payload": {"type": "agent_message", "message": "Two files."}}),
            json!({"timestamp": "2026-01-02T03:05:00.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "Now delete them"}}),
            json!({"timestamp": "2026-01-02T03:05:02.000Z", "type": "event_msg", "payload": {"type": "turn_aborted", "reason": "interrupted"}}),
        ];
        let turns = parse_codex_records(records.into_iter());
        assert_eq!(turns.len(), 2);
        let Some(first) = turns.first() else {
            panic!("missing first turn");
        };
        assert_eq!(first.user_text, "List files");
        match first.items.first() {
            Some(ImportedItem::Tool(call)) => {
                assert_eq!(call.title, "ls -la");
                assert_eq!(call.tool_kind, "execute");
                assert_eq!(call.output.as_deref(), Some("a\nb"));
            }
            other => panic!("expected tool call, got {other:?}"),
        }
        assert_eq!(
            first.items.get(1),
            Some(&ImportedItem::Assistant("Two files.".to_string()))
        );
        assert!(turns.get(1).is_some_and(|turn| turn.interrupted));
    }

    #[test]
    fn item_codex_rollout_becomes_turns() {
        let records = vec![
            json!({"timestamp": "2026-01-02T03:04:06.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "UserMessage", "id": "u", "content": [{"type": "text", "text": "Why the error?"}]}}}),
            json!({"timestamp": "2026-01-02T03:04:07.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "CommandExecution", "id": "e1", "command": ["/bin/zsh", "-lc", "rg error"], "status": "completed", "aggregated_output": "", "exit_code": 1}}}),
            json!({"timestamp": "2026-01-02T03:04:08.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "Reasoning", "id": "r", "summary_text": []}}}),
            json!({"timestamp": "2026-01-02T03:04:09.000Z", "type": "event_msg", "payload": {"type": "item_completed", "item": {"type": "AgentMessage", "id": "a", "content": [{"type": "Text", "text": "It is a config issue."}]}}}),
            // Mirrored as a response item too; must not add a duplicate turn.
            json!({"timestamp": "2026-01-02T03:04:06.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "Why the error?"}}),
        ];
        let turns = parse_codex_records(records.into_iter());
        assert_eq!(turns.len(), 1);
        let Some(turn) = turns.first() else {
            panic!("missing turn");
        };
        assert_eq!(turn.items.len(), 2);
        match turn.items.first() {
            Some(ImportedItem::Tool(call)) => {
                assert_eq!(call.title, "rg error");
                assert!(call.failed);
                assert_eq!(call.output, None);
            }
            other => panic!("expected tool call, got {other:?}"),
        }
    }

    #[test]
    fn discovery_skips_sdk_sessions_and_kingscode_rollouts() {
        let dir = match tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("tempdir failed: {err}"),
        };
        let claude_project = dir.path().join("claude/projects/-work-app");
        let codex_day = dir.path().join("codex/sessions/2026/01/02");
        for path in [&claude_project, &codex_day] {
            if let Err(err) = fs::create_dir_all(path) {
                panic!("create dir failed: {err}");
            }
        }
        let writes = [
            (
                claude_project.join("s-1.jsonl"),
                lines(&claude_records("cli")),
            ),
            (
                claude_project.join("s-2.jsonl"),
                lines(&claude_records("sdk-cli")),
            ),
            (
                codex_day.join("rollout-2026-01-02T03-04-05-c-1.jsonl"),
                lines(&[
                    json!({"type": "session_meta", "payload": {"id": "c-1", "cwd": "/work/app", "originator": "codex_cli_rs", "source": "cli"}}),
                    json!({"timestamp": "2026-01-02T03:04:06.000Z", "type": "event_msg", "payload": {"type": "user_message", "message": "Hi"}}),
                ]),
            ),
            (
                codex_day.join("rollout-2026-01-02T03-04-05-c-2.jsonl"),
                lines(&[
                    json!({"type": "session_meta", "payload": {"id": "c-2", "cwd": "/work/app", "originator": "KingsCode", "source": "vscode"}}),
                ]),
            ),
            (
                codex_day.join("rollout-2026-01-02T03-04-05-c-3.jsonl"),
                lines(&[
                    json!({"type": "session_meta", "payload": {"id": "c-3", "cwd": "/work/app", "originator": "codex_exec", "source": "exec"}}),
                ]),
            ),
        ];
        for (path, contents) in writes {
            if let Err(err) = fs::write(&path, contents) {
                panic!("write failed: {err}");
            }
        }
        let roots = SessionRoots {
            claude_projects: Some(dir.path().join("claude/projects")),
            codex_sessions: Some(dir.path().join("codex/sessions")),
        };
        let mut found: Vec<(SessionSource, String, String)> = discover_sessions(&roots)
            .into_iter()
            .map(|session| (session.source, session.session_id, session.cwd))
            .collect();
        found.sort_by(|left, right| left.1.cmp(&right.1));
        assert_eq!(
            found,
            vec![
                (
                    SessionSource::Codex,
                    "c-1".to_string(),
                    "/work/app".to_string()
                ),
                (
                    SessionSource::Claude,
                    "s-1".to_string(),
                    "/work/app".to_string()
                ),
            ]
        );
        let sessions = discover_sessions(&roots);
        let Some(claude) = sessions
            .iter()
            .find(|session| session.source == SessionSource::Claude)
        else {
            panic!("missing claude session");
        };
        let Some(parsed) = parse_session(claude) else {
            panic!("claude session did not parse");
        };
        assert_eq!(parsed.title, "Fix the login bug");
        assert_eq!(parsed.turns.len(), 2);
    }

    #[test]
    fn titles_and_paths_are_normalized() {
        assert_eq!(title_from("\n  First line  \nsecond"), "First line");
        assert_eq!(title_from(&"x".repeat(100)).chars().count(), 81);
        assert_eq!(title_from("   "), "Imported session");
        assert_eq!(normalize_workspace_path("/work/app//"), "/work/app");
        assert_eq!(normalize_workspace_path("/"), "/");
    }
}
