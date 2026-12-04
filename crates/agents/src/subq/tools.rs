//! The tools KingsCode gives SubQ models: OpenAI function definitions, how each call is
//! presented and approved, and running it in the thread's folder.
//!
//! Argument names follow Claude Code's (`file_path`, `old_string`, `command`, ...) so approval
//! rules and the work log read them the same way.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

pub(crate) const READ_FILE: &str = "read_file";
pub(crate) const LIST_DIRECTORY: &str = "list_directory";
pub(crate) const SEARCH: &str = "search";
pub(crate) const WRITE_FILE: &str = "write_file";
pub(crate) const EDIT_FILE: &str = "edit_file";
pub(crate) const RUN_COMMAND: &str = "run_command";
/// Plan mode only: hands the finished plan to the user and ends the turn.
pub(crate) const SUBMIT_PLAN: &str = "submit_plan";

const DEFAULT_READ_LINES: usize = 2000;
const MAX_LINE_CHARS: usize = 2000;
const MAX_READ_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 1000;
/// Tool output kept for the model; longer output keeps its head and tail.
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const DEFAULT_COMMAND_TIMEOUT_SECS: u64 = 120;
const MAX_COMMAND_TIMEOUT_SECS: u64 = 1800;

/// Function tools offered to the model. Plan mode only gets the read-only tools and
/// `submit_plan`.
pub(crate) fn definitions(plan_mode: bool) -> Value {
    let mut tools = vec![
        function(
            READ_FILE,
            "Read a text file. Returns lines prefixed with their 1-based line numbers. Use offset and limit for large files.",
            json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to the file, absolute or relative to the working directory." },
                    "offset": { "type": "integer", "description": "1-based line to start at. Default 1." },
                    "limit": { "type": "integer", "description": "Most lines to return. Default 2000." }
                },
                "required": ["file_path"]
            }),
        ),
        function(
            LIST_DIRECTORY,
            "List a directory's entries. Directories end with '/'.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory, absolute or relative to the working directory. Default: the working directory." }
                }
            }),
        ),
        function(
            SEARCH,
            "Search file contents with a regular expression (ripgrep syntax when available). Returns matching lines as path:line:text.",
            json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regular expression to find." },
                    "path": { "type": "string", "description": "File or directory to search. Default: the working directory." },
                    "glob": { "type": "string", "description": "Only search files matching this glob, such as '*.rs'." },
                    "case_insensitive": { "type": "boolean" }
                },
                "required": ["pattern"]
            }),
        ),
    ];
    if plan_mode {
        tools.push(function(
            SUBMIT_PLAN,
            "Present your finished plan to the user for review. Call this once, when the plan is complete; it ends your turn.",
            json!({
                "type": "object",
                "properties": {
                    "plan": { "type": "string", "description": "The plan in Markdown." }
                },
                "required": ["plan"]
            }),
        ));
    } else {
        tools.extend([
            function(
                WRITE_FILE,
                "Create a file or replace its whole content. Prefer edit_file for changes to existing files.",
                json!({
                    "type": "object",
                    "properties": {
                        "file_path": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["file_path", "content"]
                }),
            ),
            function(
                EDIT_FILE,
                "Replace exact text in a file. old_string must match the file exactly (including whitespace) and be unique unless replace_all is true. Read the file first.",
                json!({
                    "type": "object",
                    "properties": {
                        "file_path": { "type": "string" },
                        "old_string": { "type": "string" },
                        "new_string": { "type": "string" },
                        "replace_all": { "type": "boolean" }
                    },
                    "required": ["file_path", "old_string", "new_string"]
                }),
            ),
            function(
                RUN_COMMAND,
                "Run a shell command in the working directory and return its exit code and output. Not interactive: stdin is closed.",
                json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" },
                        "description": { "type": "string", "description": "A few words on what the command does, shown to the user." },
                        "timeout_seconds": { "type": "integer", "description": "Default 120, at most 1800." }
                    },
                    "required": ["command"]
                }),
            ),
        ]);
    }
    Value::Array(tools)
}

fn function(name: &str, description: &str, parameters: Value) -> Value {
    json!({
        "type": "function",
        "function": { "name": name, "description": description, "parameters": parameters },
    })
}

/// How a tool call is shown and whether it needs the user's approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Presentation {
    /// ACP tool kind (`read`, `search`, `edit`, `execute`, `think`, `other`).
    pub(crate) kind: &'static str,
    pub(crate) title: String,
    /// Files or folders the call touches, resolved against the working directory.
    pub(crate) paths: Vec<PathBuf>,
    /// Reads inside the project run without asking; everything else goes through approvals.
    pub(crate) needs_approval: bool,
}

/// Describes a call for the work log and the approval card.
pub(crate) fn present(name: &str, args: &Value, ctx: &ToolContext) -> Presentation {
    let path_arg = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
    };
    match name {
        READ_FILE | LIST_DIRECTORY | SEARCH => {
            let raw = match name {
                READ_FILE => path_arg("file_path"),
                _ => path_arg("path"),
            };
            let path = match raw {
                Some(raw) => ctx.resolve(raw),
                None => ctx.cwd.clone(),
            };
            let shown = ctx.display(&path);
            let (kind, title) = match name {
                READ_FILE => ("read", format!("Read {shown}")),
                LIST_DIRECTORY => ("read", format!("List {shown}")),
                _ => {
                    let pattern = match args.get("pattern").and_then(Value::as_str) {
                        Some(pattern) => pattern,
                        None => "",
                    };
                    ("search", format!("Search \"{pattern}\" in {shown}"))
                }
            };
            Presentation {
                kind,
                title,
                needs_approval: !ctx.is_inside_roots(&path),
                paths: vec![path],
            }
        }
        WRITE_FILE | EDIT_FILE => {
            let path = match path_arg("file_path") {
                Some(raw) => ctx.resolve(raw),
                None => ctx.cwd.clone(),
            };
            let verb = if name == WRITE_FILE { "Write" } else { "Edit" };
            Presentation {
                kind: "edit",
                title: format!("{verb} {}", ctx.display(&path)),
                paths: vec![path],
                needs_approval: true,
            }
        }
        RUN_COMMAND => {
            let command = match args.get("command").and_then(Value::as_str) {
                Some(command) => command.trim(),
                None => "",
            };
            let title = match args
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
            {
                Some(description) => format!("{description}: {command}"),
                None => command.to_string(),
            };
            Presentation {
                kind: "execute",
                title,
                paths: Vec::new(),
                needs_approval: true,
            }
        }
        SUBMIT_PLAN => Presentation {
            kind: "think",
            title: "Proposed plan".to_string(),
            paths: Vec::new(),
            needs_approval: false,
        },
        other => Presentation {
            kind: "other",
            title: other.to_string(),
            paths: Vec::new(),
            needs_approval: true,
        },
    }
}

/// The folder a thread works in, the other folders it may read freely, and the environment
/// its commands get.
#[derive(Debug, Clone)]
pub(crate) struct ToolContext {
    pub(crate) cwd: PathBuf,
    /// Folders (besides `cwd`) whose files can be read without asking.
    pub(crate) extra_roots: Vec<PathBuf>,
    pub(crate) env: BTreeMap<String, String>,
}

impl ToolContext {
    /// `raw` as an absolute path: `~` expands to the home folder and relative paths start at
    /// the working directory. `.` and `..` are resolved without touching the disk.
    pub(crate) fn resolve(&self, raw: &str) -> PathBuf {
        let raw = raw.trim();
        let home = self
            .env
            .get("HOME")
            .or_else(|| self.env.get("USERPROFILE"))
            .map(PathBuf::from);
        let expanded = match (raw.strip_prefix('~'), home) {
            (Some(""), Some(home)) => home,
            (Some(rest), Some(home)) if rest.starts_with('/') || rest.starts_with('\\') => {
                home.join(rest.trim_start_matches(['/', '\\']))
            }
            _ => PathBuf::from(raw),
        };
        let joined = if expanded.is_absolute() {
            expanded
        } else {
            self.cwd.join(expanded)
        };
        normalize(&joined)
    }

    /// Whether `path` lies in the working directory or another readable folder, following
    /// symlinks for whatever part of it exists.
    pub(crate) fn is_inside_roots(&self, path: &Path) -> bool {
        let path = canonical_prefix(path);
        std::iter::once(&self.cwd)
            .chain(self.extra_roots.iter())
            .any(|root| path.starts_with(canonical_prefix(root)))
    }

    /// `path` relative to the working directory when inside it.
    pub(crate) fn display(&self, path: &Path) -> String {
        match path.strip_prefix(&self.cwd) {
            Ok(relative) if relative.as_os_str().is_empty() => ".".to_string(),
            Ok(relative) => relative.display().to_string(),
            Err(_) => path.display().to_string(),
        }
    }
}

/// Lexically resolves `.` and `..`.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `path` with its longest existing ancestor canonicalized, so a symlink cannot make a path
/// outside the roots look inside them.
fn canonical_prefix(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(&existing) {
            let mut out = canonical;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (
            existing.file_name().map(std::ffi::OsStr::to_os_string),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// A finished call's output for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolOutcome {
    pub(crate) output: String,
    pub(crate) failed: bool,
}

impl ToolOutcome {
    fn ok(output: String) -> Self {
        Self {
            output: truncate_middle(output, MAX_OUTPUT_BYTES),
            failed: false,
        }
    }

    fn err(output: impl Into<String>) -> Self {
        Self {
            output: truncate_middle(output.into(), MAX_OUTPUT_BYTES),
            failed: true,
        }
    }
}

/// Runs an approved call. `submit_plan` is handled by the caller.
pub(crate) async fn execute(
    name: &str,
    args: &Value,
    ctx: &ToolContext,
    cancel: &CancellationToken,
) -> ToolOutcome {
    match name {
        READ_FILE => read_file(args, ctx).await,
        LIST_DIRECTORY => list_directory(args, ctx).await,
        SEARCH => search(args, ctx, cancel).await,
        WRITE_FILE => write_file(args, ctx).await,
        EDIT_FILE => edit_file(args, ctx).await,
        RUN_COMMAND => run_command(args, ctx, cancel).await,
        other => ToolOutcome::err(format!("Unknown tool '{other}'.")),
    }
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolOutcome> {
    match args.get(key).and_then(Value::as_str) {
        Some(value) => Ok(value),
        None => Err(ToolOutcome::err(format!(
            "Missing required argument '{key}'."
        ))),
    }
}

fn positive_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
        .and_then(|n| usize::try_from(n).ok())
}

async fn read_file(args: &Value, ctx: &ToolContext) -> ToolOutcome {
    let raw = match required_str(args, "file_path") {
        Ok(raw) => raw,
        Err(outcome) => return outcome,
    };
    let path = ctx.resolve(raw);
    match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_dir() => {
            return ToolOutcome::err(format!(
                "{} is a directory; use list_directory.",
                path.display()
            ));
        }
        Ok(meta) if meta.len() > MAX_READ_FILE_BYTES => {
            return ToolOutcome::err(format!(
                "{} is {} bytes, too large to read. Use search or run_command (head, sed) instead.",
                path.display(),
                meta.len()
            ));
        }
        Ok(_) => {}
        Err(err) => return ToolOutcome::err(format!("Can't read {}: {err}", path.display())),
    }
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) => return ToolOutcome::err(format!("Can't read {}: {err}", path.display())),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return ToolOutcome::err(format!("{} is not a UTF-8 text file.", path.display()));
    };
    let offset = match positive_arg(args, "offset") {
        Some(offset) => offset,
        None => 1,
    };
    let limit = match positive_arg(args, "limit") {
        Some(limit) => limit,
        None => DEFAULT_READ_LINES,
    };
    let total = text.lines().count();
    if total == 0 {
        return ToolOutcome::ok("(empty file)".to_string());
    }
    let mut out = String::new();
    for (number, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        let line: String = if line.chars().count() > MAX_LINE_CHARS {
            let mut cut: String = line.chars().take(MAX_LINE_CHARS).collect();
            cut.push_str(" …");
            cut
        } else {
            line.to_string()
        };
        out.push_str(&format!("{:>6}\t{line}\n", number + 1));
    }
    if out.is_empty() {
        return ToolOutcome::err(format!(
            "offset {offset} is past the end of the file ({total} lines)."
        ));
    }
    let last = (offset - 1).saturating_add(limit).min(total);
    if last < total {
        out.push_str(&format!(
            "… showing lines {offset}-{last} of {total}; pass offset {} to continue.\n",
            last + 1
        ));
    }
    ToolOutcome::ok(out)
}

async fn list_directory(args: &Value, ctx: &ToolContext) -> ToolOutcome {
    let path = match args
        .get("path")
        .and_then(Value::as_str)
        .filter(|raw| !raw.trim().is_empty())
    {
        Some(raw) => ctx.resolve(raw),
        None => ctx.cwd.clone(),
    };
    let mut reader = match tokio::fs::read_dir(&path).await {
        Ok(reader) => reader,
        Err(err) => return ToolOutcome::err(format!("Can't list {}: {err}", path.display())),
    };
    let mut entries: Vec<String> = Vec::new();
    loop {
        match reader.next_entry().await {
            Ok(Some(entry)) => {
                let mut name = entry.file_name().to_string_lossy().into_owned();
                if let Ok(kind) = entry.file_type().await
                    && kind.is_dir()
                {
                    name.push('/');
                }
                entries.push(name);
            }
            Ok(None) => break,
            Err(err) => return ToolOutcome::err(format!("Can't list {}: {err}", path.display())),
        }
    }
    if entries.is_empty() {
        return ToolOutcome::ok("(empty directory)".to_string());
    }
    entries.sort();
    let total = entries.len();
    let mut out = entries
        .into_iter()
        .take(MAX_LIST_ENTRIES)
        .collect::<Vec<_>>()
        .join("\n");
    if total > MAX_LIST_ENTRIES {
        out.push_str(&format!("\n… and {} more", total - MAX_LIST_ENTRIES));
    }
    ToolOutcome::ok(out)
}

async fn search(args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutcome {
    let pattern = match required_str(args, "pattern") {
        Ok(pattern) => pattern,
        Err(outcome) => return outcome,
    };
    let path = match args
        .get("path")
        .and_then(Value::as_str)
        .filter(|raw| !raw.trim().is_empty())
    {
        Some(raw) => ctx.resolve(raw),
        None => ctx.cwd.clone(),
    };
    let glob = args
        .get("glob")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|glob| !glob.is_empty());
    let case_insensitive = args.get("case_insensitive").and_then(Value::as_bool) == Some(true);
    let use_rg = kingscode_env::shell::resolve_command_in_env("rg", &ctx.env).is_some();
    let mut argv: Vec<String> = Vec::new();
    if use_rg {
        argv.extend(
            [
                "rg",
                "--line-number",
                "--no-heading",
                "--color",
                "never",
                "--max-columns",
                "400",
            ]
            .map(str::to_string),
        );
        if case_insensitive {
            argv.push("--ignore-case".to_string());
        }
        if let Some(glob) = glob {
            argv.push("--glob".to_string());
            argv.push(glob.to_string());
        }
    } else {
        argv.extend(["grep", "-rnE", "--binary-files=without-match"].map(str::to_string));
        if case_insensitive {
            argv.push("-i".to_string());
        }
        if let Some(glob) = glob {
            argv.push(format!("--include={glob}"));
        }
    }
    argv.push("-e".to_string());
    argv.push(pattern.to_string());
    argv.push("--".to_string());
    argv.push(path.to_string_lossy().into_owned());

    let Some((program, rest)) = argv.split_first() else {
        return ToolOutcome::err("Search could not start.");
    };
    let mut command = kingscode_env::shell::resolved_tokio_command(program, &ctx.env);
    command.args(rest);
    match run_captured(command, ctx, Duration::from_secs(120), cancel).await {
        Ok(run) => match run.code {
            Some(0) => ToolOutcome::ok(relative_matches(&run.output, ctx)),
            Some(1) if run.output.trim().is_empty() => ToolOutcome::ok("No matches.".to_string()),
            _ => ToolOutcome::err(format!("Search failed: {}", run.output.trim())),
        },
        Err(message) => ToolOutcome::err(message),
    }
}

/// Shortens `cwd/`-prefixed paths in search output.
fn relative_matches(output: &str, ctx: &ToolContext) -> String {
    let prefix = format!("{}{}", ctx.cwd.display(), std::path::MAIN_SEPARATOR);
    output.replace(&prefix, "")
}

async fn write_file(args: &Value, ctx: &ToolContext) -> ToolOutcome {
    let raw = match required_str(args, "file_path") {
        Ok(raw) => raw,
        Err(outcome) => return outcome,
    };
    let content = match required_str(args, "content") {
        Ok(content) => content,
        Err(outcome) => return outcome,
    };
    let path = ctx.resolve(raw);
    if let Some(parent) = path.parent()
        && let Err(err) = tokio::fs::create_dir_all(parent).await
    {
        return ToolOutcome::err(format!("Can't create {}: {err}", parent.display()));
    }
    let existed = tokio::fs::try_exists(&path)
        .await
        .is_ok_and(|exists| exists);
    match tokio::fs::write(&path, content).await {
        Ok(()) => ToolOutcome::ok(format!(
            "{} {} ({} lines).",
            if existed { "Replaced" } else { "Created" },
            ctx.display(&path),
            content.lines().count()
        )),
        Err(err) => ToolOutcome::err(format!("Can't write {}: {err}", path.display())),
    }
}

async fn edit_file(args: &Value, ctx: &ToolContext) -> ToolOutcome {
    let raw = match required_str(args, "file_path") {
        Ok(raw) => raw,
        Err(outcome) => return outcome,
    };
    let old = match required_str(args, "old_string") {
        Ok(old) => old,
        Err(outcome) => return outcome,
    };
    let new = match required_str(args, "new_string") {
        Ok(new) => new,
        Err(outcome) => return outcome,
    };
    let replace_all = args.get("replace_all").and_then(Value::as_bool) == Some(true);
    match apply_edit(&ctx.resolve(raw), old, new, replace_all).await {
        Ok(message) => ToolOutcome::ok(message),
        Err(message) => ToolOutcome::err(message),
    }
}

async fn apply_edit(
    path: &Path,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<String, String> {
    if old.is_empty() {
        return Err("old_string is empty; use write_file to create a file.".to_string());
    }
    if old == new {
        return Err("old_string and new_string are the same.".to_string());
    }
    let text = match tokio::fs::read_to_string(path).await {
        Ok(text) => text,
        Err(err) => return Err(format!("Can't read {}: {err}", path.display())),
    };
    let count = text.matches(old).count();
    let updated = match count {
        0 => {
            return Err(format!(
                "old_string was not found in {}. Read the file and copy the text exactly.",
                path.display()
            ));
        }
        1 => text.replacen(old, new, 1),
        many if replace_all => {
            let _ = many;
            text.replace(old, new)
        }
        many => {
            return Err(format!(
                "old_string appears {many} times in {}. Add surrounding lines to make it unique, or set replace_all.",
                path.display()
            ));
        }
    };
    match tokio::fs::write(path, updated).await {
        Ok(()) => Ok(format!(
            "Edited {} ({count} replacement{}).",
            path.display(),
            if count == 1 { "" } else { "s" }
        )),
        Err(err) => Err(format!("Can't write {}: {err}", path.display())),
    }
}

async fn run_command(args: &Value, ctx: &ToolContext, cancel: &CancellationToken) -> ToolOutcome {
    let script = match required_str(args, "command") {
        Ok(script) if !script.trim().is_empty() => script,
        Ok(_) => return ToolOutcome::err("command is empty."),
        Err(outcome) => return outcome,
    };
    let timeout_secs = match args.get("timeout_seconds").and_then(Value::as_u64) {
        Some(secs) if secs > 0 => secs.min(MAX_COMMAND_TIMEOUT_SECS),
        _ => DEFAULT_COMMAND_TIMEOUT_SECS,
    };
    let command = if cfg!(windows) {
        // Through the shared helper so `CREATE_NO_WINDOW` is set: the daemon runs under a
        // GUI-subsystem process, and a bare `cmd` would flash a console window per call.
        let mut command = kingscode_env::shell::resolved_tokio_command("cmd", &ctx.env);
        command.arg("/C").arg(script);
        command
    } else {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.arg("-c").arg(script);
        command
    };
    match run_captured(command, ctx, Duration::from_secs(timeout_secs), cancel).await {
        Ok(run) => {
            let status = match (run.code, run.timed_out) {
                (_, true) => format!("Timed out after {timeout_secs}s and was stopped."),
                (Some(code), false) => format!("Exit code {code}."),
                (None, false) => "Stopped by a signal.".to_string(),
            };
            let body = if run.output.trim().is_empty() {
                "(no output)".to_string()
            } else {
                run.output
            };
            let failed = run.timed_out || run.code != Some(0);
            let outcome = format!("{status}\n{body}");
            if failed {
                ToolOutcome::err(outcome)
            } else {
                ToolOutcome::ok(outcome)
            }
        }
        Err(message) => ToolOutcome::err(message),
    }
}

struct CapturedRun {
    code: Option<i32>,
    output: String,
    timed_out: bool,
}

/// Runs `command` in the working directory with stdout and stderr interleaved into one buffer,
/// stopping its whole process group on timeout or cancellation.
async fn run_captured(
    mut command: tokio::process::Command,
    ctx: &ToolContext,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<CapturedRun, String> {
    command
        .current_dir(&ctx.cwd)
        .env_clear()
        .envs(&ctx.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => return Err(format!("Couldn't start the command: {err}")),
    };
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let collected = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<u8>::new()));
    let readers = [
        stdout.map(|pipe| tokio::spawn(drain(pipe, std::sync::Arc::clone(&collected)))),
        stderr.map(|pipe| tokio::spawn(drain(pipe, std::sync::Arc::clone(&collected)))),
    ];

    let mut timed_out = false;
    let code = tokio::select! {
        status = child.wait() => match status {
            Ok(status) => status.code(),
            Err(err) => return Err(format!("The command failed: {err}")),
        },
        () = tokio::time::sleep(timeout) => {
            timed_out = true;
            stop_process_tree(pid, &mut child).await;
            None
        }
        () = cancel.cancelled() => {
            stop_process_tree(pid, &mut child).await;
            return Err("Cancelled.".to_string());
        }
    };
    for reader in readers.into_iter().flatten() {
        // Output from a background process that kept the pipe open is not waited for.
        let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
    }
    let bytes = std::mem::take(&mut *collected.lock());
    Ok(CapturedRun {
        code,
        output: String::from_utf8_lossy(&bytes).into_owned(),
        timed_out,
    })
}

async fn drain(
    mut pipe: impl tokio::io::AsyncRead + Unpin,
    sink: std::sync::Arc<parking_lot::Mutex<Vec<u8>>>,
) {
    let mut buf = [0_u8; 8192];
    loop {
        match pipe.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                let Some(chunk) = buf.get(..n) else {
                    return;
                };
                let mut collected = sink.lock();
                // Keep memory bounded: past twice the output budget, only the start and the
                // newest bytes matter, which truncate_middle keeps anyway.
                if collected.len() > MAX_OUTPUT_BYTES * 4 {
                    let keep_from = collected.len() - MAX_OUTPUT_BYTES;
                    let tail: Vec<u8> = collected.split_off(keep_from);
                    collected.truncate(MAX_OUTPUT_BYTES);
                    collected.extend_from_slice(b"\n... (output truncated) ...\n");
                    collected.extend_from_slice(&tail);
                }
                collected.extend_from_slice(chunk);
            }
        }
    }
}

async fn stop_process_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()) {
        let _ = nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(pid),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    #[cfg(windows)]
    if let Some(pid) = pid {
        crate::process::kill_windows_process_tree(pid).await;
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
    let _ = child.kill().await;
}

/// Keeps the first and last halves of `text` when it is longer than `max_bytes`.
fn truncate_middle(text: String, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text;
    }
    let half = max_bytes / 2;
    let mut head_end = half;
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len() - half;
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let (head, _) = text.split_at(head_end);
    let (_, tail) = text.split_at(tail_start);
    format!(
        "{head}\n... ({} bytes omitted) ...\n{tail}",
        tail_start - head_end
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> ToolContext {
        let mut env: BTreeMap<String, String> = std::env::vars().collect();
        env.insert("HOME".to_string(), "/home/me".to_string());
        ToolContext {
            cwd: dir.to_path_buf(),
            extra_roots: Vec::new(),
            env,
        }
    }

    #[test]
    fn resolve_expands_home_and_relative_paths() {
        let ctx = ctx(Path::new("/work/repo"));
        assert_eq!(
            ctx.resolve("src/../lib.rs"),
            PathBuf::from("/work/repo/lib.rs")
        );
        assert_eq!(ctx.resolve("/etc/hosts"), PathBuf::from("/etc/hosts"));
        assert_eq!(
            ctx.resolve("~/notes.md"),
            PathBuf::from("/home/me/notes.md")
        );
        assert_eq!(ctx.display(&PathBuf::from("/work/repo/a/b.rs")), "a/b.rs");
        assert_eq!(ctx.display(&PathBuf::from("/work/repo")), ".");
    }

    #[test]
    fn reads_inside_the_project_skip_approval_but_edits_and_commands_do_not() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        let ctx = ctx(dir.path());
        let read = present(READ_FILE, &json!({"file_path": "src/main.rs"}), &ctx);
        assert_eq!(read.kind, "read");
        assert!(!read.needs_approval);
        let outside = present(READ_FILE, &json!({"file_path": "../secrets.txt"}), &ctx);
        assert!(outside.needs_approval);
        let edit = present(EDIT_FILE, &json!({"file_path": "a.rs"}), &ctx);
        assert_eq!(edit.kind, "edit");
        assert!(edit.needs_approval);
        let run = present(
            RUN_COMMAND,
            &json!({"command": "cargo test", "description": "Run tests"}),
            &ctx,
        );
        assert_eq!(run.kind, "execute");
        assert_eq!(run.title, "Run tests: cargo test");
        assert!(run.needs_approval);
    }

    #[test]
    fn plan_mode_offers_only_read_tools_and_submit_plan() {
        let names = |plan: bool| -> Vec<String> {
            match definitions(plan).as_array() {
                Some(tools) => tools
                    .iter()
                    .filter_map(|tool| tool.pointer("/function/name").and_then(Value::as_str))
                    .map(str::to_string)
                    .collect(),
                None => Vec::new(),
            }
        };
        assert_eq!(
            names(true),
            vec![READ_FILE, LIST_DIRECTORY, SEARCH, SUBMIT_PLAN]
        );
        assert!(names(false).contains(&RUN_COMMAND.to_string()));
        assert!(!names(false).contains(&SUBMIT_PLAN.to_string()));
    }

    #[tokio::test]
    async fn write_read_and_edit_round_trip() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        let ctx = ctx(dir.path());
        let cancel = CancellationToken::new();
        let wrote = execute(
            WRITE_FILE,
            &json!({"file_path": "nested/a.txt", "content": "one\ntwo\ntwo\n"}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(!wrote.failed, "{}", wrote.output);

        let ambiguous = execute(
            EDIT_FILE,
            &json!({"file_path": "nested/a.txt", "old_string": "two", "new_string": "2"}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(ambiguous.failed);
        assert!(ambiguous.output.contains("appears 2 times"));

        let edited = execute(
            EDIT_FILE,
            &json!({"file_path": "nested/a.txt", "old_string": "two", "new_string": "2", "replace_all": true}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(!edited.failed, "{}", edited.output);

        let read = execute(
            READ_FILE,
            &json!({"file_path": "nested/a.txt", "offset": 2, "limit": 1}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(!read.failed);
        assert!(read.output.starts_with("     2\t2\n"));
        assert!(read.output.contains("showing lines 2-2 of 3"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_command_reports_exit_code_output_and_timeouts() {
        let Ok(dir) = tempfile::tempdir() else {
            panic!("tempdir");
        };
        let ctx = ctx(dir.path());
        let cancel = CancellationToken::new();
        let ok = execute(
            RUN_COMMAND,
            &json!({"command": "echo hi; echo oops >&2"}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(!ok.failed, "{}", ok.output);
        assert!(ok.output.starts_with("Exit code 0."));
        assert!(ok.output.contains("hi") && ok.output.contains("oops"));

        let failed = execute(RUN_COMMAND, &json!({"command": "exit 3"}), &ctx, &cancel).await;
        assert!(failed.failed);
        assert!(failed.output.starts_with("Exit code 3."));

        let slow = execute(
            RUN_COMMAND,
            &json!({"command": "sleep 30", "timeout_seconds": 1}),
            &ctx,
            &cancel,
        )
        .await;
        assert!(slow.failed);
        assert!(slow.output.starts_with("Timed out after 1s"));
    }

    #[test]
    fn truncate_middle_keeps_head_and_tail() {
        let text = format!("{}{}", "a".repeat(100), "b".repeat(100));
        let cut = truncate_middle(text, 40);
        assert!(cut.starts_with(&"a".repeat(20)));
        assert!(cut.ends_with(&"b".repeat(20)));
        assert!(cut.contains("160 bytes omitted"));
    }
}
