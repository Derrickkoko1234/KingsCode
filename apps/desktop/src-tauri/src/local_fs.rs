//! Read-only local filesystem and Git queries used by the embedded web client.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

/// Explicit timeout for every Git subprocess invoked by `local_fs`.
pub const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum bytes buffered from stdout or stderr of a single `local_fs` Git subprocess (16 MiB).
const MAX_LOCAL_GIT_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FilesystemBrowseEntry {
    name: String,
    full_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectEntry {
    path: String,
    kind: &'static str,
}

fn expand_path(path: &str, cwd: Option<&str>) -> Result<PathBuf, String> {
    let expanded = if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let Some(home) = home else {
            return Err("Could not locate the current user's home directory".to_string());
        };
        let mut expanded = PathBuf::from(home);
        let suffix = match path.strip_prefix("~/") {
            Some(suffix) => suffix,
            None => match path.strip_prefix("~\\") {
                Some(suffix) => suffix,
                None => "",
            },
        };
        if !suffix.is_empty() {
            expanded.push(suffix);
        }
        expanded
    } else {
        PathBuf::from(path)
    };
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    let base = match cwd {
        Some(cwd) => PathBuf::from(cwd),
        None => match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                return Err(format!(
                    "Could not determine the current directory: {error}"
                ));
            }
        },
    };
    Ok(base.join(expanded))
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) => {
            return Err(format!(
                "Could not open folder '{}': {error}",
                path.display()
            ));
        }
    };
    let metadata = match fs::metadata(&canonical) {
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(format!(
                "Could not inspect folder '{}': {error}",
                canonical.display()
            ));
        }
    };
    if !metadata.is_dir() {
        return Err(format!("'{}' is not a folder", canonical.display()));
    }
    Ok(canonical)
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Returns the child folders of a host path for the add-project picker.
pub fn browse(partial_path: &str, cwd: Option<&str>) -> Result<Value, String> {
    let requested = match expand_path(partial_path, cwd) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let directory = match canonical_directory(&requested) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let mut entries = Vec::new();
    let directory_entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) => {
            return Err(format!(
                "Could not list folder '{}': {error}",
                directory.display()
            ));
        }
    };
    for entry in directory_entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let is_directory = match entry.file_type() {
            Ok(file_type) if file_type.is_symlink() => entry.path().is_dir(),
            Ok(file_type) => file_type.is_dir(),
            Err(_) => false,
        };
        if !is_directory {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        entries.push(FilesystemBrowseEntry {
            name,
            full_path: normalized_path(&entry.path()),
        });
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok(json!({ "parentPath": normalized_path(&directory), "entries": entries }))
}

/// Returns one project-relative folder listing, constrained to the project root.
pub fn list_project_entries(
    cwd: &str,
    directory_path: &str,
    allowed_roots: &[String],
) -> Result<Value, String> {
    let root_input = match expand_path(cwd, None) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let root = match canonical_directory(&root_input) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    if !allowed_roots.iter().any(|allowed_root| {
        match canonical_directory(Path::new(allowed_root)) {
            Ok(path) => path == root,
            Err(_) => false,
        }
    }) {
        return Err("The requested folder is not a registered project or worktree".to_string());
    }
    let requested = match expand_path(directory_path, Some(cwd)) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let directory = match canonical_directory(&requested) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    if !directory.starts_with(&root) {
        return Err("The requested folder is outside this project".to_string());
    }
    let directory_entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) => {
            return Err(format!(
                "Could not list folder '{}': {error}",
                directory.display()
            ));
        }
    };
    let mut entries = Vec::new();
    for entry in directory_entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        if entry.file_name().to_string_lossy() == ".git" {
            continue;
        }
        let path = entry.path();
        let kind = match fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => "directory",
            Ok(_) => "file",
            Err(_) => continue,
        };
        let relative = match path.strip_prefix(&root) {
            Ok(path) => path,
            Err(_) => continue,
        };
        let relative_path = normalized_path(relative).replace('\\', "/");
        if !relative_path.is_empty() {
            entries.push(ProjectEntry {
                path: relative_path,
                kind,
            });
        }
    }
    entries.sort_by_key(|entry| entry.path.to_lowercase());
    Ok(json!({ "entries": entries, "truncated": false }))
}

fn kill_process_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pgid) = i32::try_from(child.id())
            && pgid > 0
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            unsafe {
                let _ = kill(-pgid, 9);
            }
        }
    }
    let _ = child.kill();
}

fn read_pipe_bounded<R: Read>(pipe: Option<R>, max_output_bytes: u64) -> (Vec<u8>, bool) {
    let mut buf = Vec::new();
    if let Some(pipe) = pipe {
        let limit = max_output_bytes.saturating_add(1);
        let _ = pipe.take(limit).read_to_end(&mut buf);
    }
    let exceeded = match u64::try_from(buf.len()) {
        Ok(len) => len > max_output_bytes,
        Err(_) => true,
    };
    (buf, exceeded)
}

fn run_command_with_timeout(
    cmd: Command,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    run_command_with_timeout_and_limit(cmd, timeout, MAX_LOCAL_GIT_OUTPUT_BYTES)
}

fn run_command_with_timeout_and_limit(
    mut cmd: Command,
    timeout: Duration,
    max_output_bytes: u64,
) -> Result<std::process::Output, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => return Err(format!("Could not run Git: {error}")),
    };

    // Drain stdout and stderr concurrently with a bounded cap so large outputs cannot fill
    // the OS pipe buffer or grow memory unboundedly while waiting for process exit.
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle =
        std::thread::spawn(move || read_pipe_bounded(stdout_pipe, max_output_bytes));
    let stderr_handle =
        std::thread::spawn(move || read_pipe_bounded(stderr_pipe, max_output_bytes));

    let deadline = Instant::now() + timeout;
    let mut poll_sleep = Duration::from_millis(2);
    let max_poll_sleep = Duration::from_millis(25);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    kill_process_group(&mut child);
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(format!(
                        "Git command timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(poll_sleep.min(remaining));
                poll_sleep = (poll_sleep * 2).min(max_poll_sleep);
            }
            Err(error) => {
                kill_process_group(&mut child);
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(format!("Could not wait for Git: {error}"));
            }
        }
    };

    let (stdout, stdout_exceeded) = match stdout_handle.join() {
        Ok(res) => res,
        Err(_) => (Vec::new(), false),
    };
    let (stderr, stderr_exceeded) = match stderr_handle.join() {
        Ok(res) => res,
        Err(_) => (Vec::new(), false),
    };
    if stdout_exceeded || stderr_exceeded {
        return Err(format!(
            "Git command output exceeded {max_output_bytes} byte limit"
        ));
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn git_output(cwd: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = Command::new("git");
    kingscode_env::shell::hide_std_console_window(&mut cmd);
    cmd.arg("-C").arg(cwd).args(args);
    run_command_with_timeout(cmd, GIT_COMMAND_TIMEOUT)
}

fn trimmed_stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Returns a paginated, contract-shaped list of local and remote branches.
pub fn list_git_refs(
    cwd: &str,
    query: &str,
    cursor: usize,
    limit: usize,
    include_matching_remote_refs: bool,
    ref_kind: &str,
    allowed_roots: &[String],
) -> Result<Value, String> {
    let canonical_cwd = match fs::canonicalize(cwd) {
        Ok(path) => path,
        Err(error) => return Err(format!("Could not open Git folder '{cwd}': {error}")),
    };
    if !allowed_roots.iter().any(|allowed_root| {
        match canonical_directory(Path::new(allowed_root)) {
            Ok(path) => path == canonical_cwd,
            Err(_) => false,
        }
    }) {
        return Err("The requested folder is not a registered project or worktree".to_string());
    }
    let root_result = match git_output(cwd, &["rev-parse", "--show-toplevel"]) {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    if !root_result.status.success() {
        return Ok(json!({
            "refs": [], "isRepo": false, "hasPrimaryRemote": false,
            "nextCursor": null, "totalCount": 0
        }));
    }
    let root = trimmed_stdout(&root_result);
    let current_result = match git_output(cwd, &["branch", "--show-current"]) {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    let current = trimmed_stdout(&current_result);
    let default_result = match git_output(
        cwd,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    ) {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    let default_remote = trimmed_stdout(&default_result);
    let default_branch = match default_remote.strip_prefix("origin/") {
        Some(branch) => branch,
        None => &default_remote,
    };
    let primary_remote = match git_output(cwd, &["config", "--get", "remote.origin.url"]) {
        Ok(output) => output.status.success(),
        Err(error) => return Err(error),
    };
    let refs_result = match git_output(
        cwd,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(upstream)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ],
    ) {
        Ok(output) => output,
        Err(error) => return Err(error),
    };
    if !refs_result.status.success() {
        return Err(format!(
            "Could not list Git refs: {}",
            trimmed_stdout(&refs_result)
        ));
    }
    let allow_remote = ref_kind != "local" || include_matching_remote_refs;
    let allow_local = ref_kind != "remote";
    let query = query.to_lowercase();
    let mut refs = Vec::new();
    for line in String::from_utf8_lossy(&refs_result.stdout).lines() {
        let mut fields = line.split('\0');
        let Some(full_name) = fields.next() else {
            continue;
        };
        let upstream = match fields.next() {
            Some(upstream) => upstream,
            None => "",
        };
        let symref = match fields.next() {
            Some(symref) => symref,
            None => "",
        };
        if !symref.is_empty() || full_name.ends_with("/HEAD") {
            continue;
        }
        let (name, is_remote, remote_name) =
            if let Some(name) = full_name.strip_prefix("refs/heads/") {
                if !allow_local {
                    continue;
                }
                (name, false, String::new())
            } else if let Some(name) = full_name.strip_prefix("refs/remotes/") {
                if !allow_remote {
                    continue;
                }
                let Some((remote, branch)) = name.split_once('/') else {
                    continue;
                };
                (branch, true, remote.to_string())
            } else {
                continue;
            };
        if !query.is_empty() && !name.to_lowercase().contains(&query) {
            continue;
        }
        let current_ref = !is_remote && name == current;
        let upstream_name = match upstream.strip_prefix("refs/remotes/") {
            Some(name) => name,
            None => "",
        };
        let upstream_remote = match upstream_name.split('/').next() {
            Some(remote) => remote,
            None => "",
        };
        let remote_name = if is_remote {
            remote_name
        } else {
            upstream_remote.to_string()
        };
        let mut listed_ref = json!({
            "name": if is_remote { format!("{remote_name}/{name}") } else { name.to_string() },
            "current": current_ref,
            "isDefault": !is_remote && name == default_branch,
            "worktreePath": if current_ref { json!(root) } else { Value::Null },
        });
        if is_remote && let Some(fields) = listed_ref.as_object_mut() {
            fields.insert("isRemote".to_string(), json!(true));
        }
        if !remote_name.is_empty()
            && let Some(fields) = listed_ref.as_object_mut()
        {
            fields.insert("remoteName".to_string(), json!(remote_name));
        }
        if !upstream.is_empty()
            && let Some(fields) = listed_ref.as_object_mut()
        {
            fields.insert("upstreamRef".to_string(), json!(upstream));
        }
        refs.push(listed_ref);
    }
    refs.sort_by(|left, right| {
        ref_name(left)
            .to_lowercase()
            .cmp(&ref_name(right).to_lowercase())
    });
    let total_count = refs.len();
    let start = cursor.min(total_count);
    let end = start.saturating_add(limit.clamp(1, 500)).min(total_count);
    let page: Vec<Value> = refs
        .into_iter()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    let next_cursor = if end < total_count {
        json!(end)
    } else {
        Value::Null
    };
    Ok(json!({
        "refs": page,
        "isRepo": true,
        "isAtRepositoryRoot": cwd == root,
        "hasPrimaryRemote": primary_remote,
        "nextCursor": next_cursor,
        "totalCount": total_count,
    }))
}

fn ref_name(value: &Value) -> &str {
    match value.get("name").and_then(Value::as_str) {
        Some(name) => name,
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::{browse, list_git_refs, list_project_entries};
    use serde_json::Value;
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    fn run_git(root: &Path, args: &[&str]) {
        let output = Command::new("git").arg("-C").arg(root).args(args).output();
        match output {
            Ok(output) if output.status.success() => {}
            Ok(output) => panic!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) => panic!("could not run git: {error}"),
        }
    }

    #[test]
    fn lists_project_entries_and_rejects_paths_outside_root() {
        let root = match tempfile::tempdir() {
            Ok(root) => root,
            Err(error) => panic!("could not create test directory: {error}"),
        };
        if let Err(error) = fs::create_dir(root.path().join("src")) {
            panic!("could not create test folder: {error}");
        }
        if let Err(error) = fs::write(root.path().join("README.md"), "hello") {
            panic!("could not create test file: {error}");
        }
        let root_path = match fs::canonicalize(root.path()) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(error) => panic!("could not resolve test directory: {error}"),
        };
        let result = match list_project_entries(&root_path, "", std::slice::from_ref(&root_path)) {
            Ok(result) => result,
            Err(error) => panic!("project listing failed: {error}"),
        };
        assert_eq!(
            result
                .get("entries")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(2)
        );
        assert!(list_project_entries(&root_path, "../", std::slice::from_ref(&root_path)).is_err());
    }

    #[test]
    fn browses_directories_and_returns_contract_shaped_refs_for_non_repositories() {
        let root = match tempfile::tempdir() {
            Ok(root) => root,
            Err(error) => panic!("could not create test directory: {error}"),
        };
        if let Err(error) = fs::create_dir(root.path().join("folder")) {
            panic!("could not create test folder: {error}");
        }
        let root_path = match fs::canonicalize(root.path()) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(error) => panic!("could not resolve test directory: {error}"),
        };
        let listing = match browse(&root_path, None) {
            Ok(listing) => listing,
            Err(error) => panic!("browse failed: {error}"),
        };
        assert_eq!(
            listing
                .get("entries")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(
            listing.get("parentPath").and_then(Value::as_str),
            Some(root_path.as_str())
        );
        let refs = match list_git_refs(
            &root_path,
            "",
            0,
            100,
            false,
            "all",
            std::slice::from_ref(&root_path),
        ) {
            Ok(refs) => refs,
            Err(error) => panic!("ref listing failed: {error}"),
        };
        assert_eq!(refs.get("isRepo").and_then(Value::as_bool), Some(false));
        assert_eq!(
            refs.get("refs").and_then(Value::as_array).map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn lists_local_git_branches_using_the_vcs_contract() {
        let root = match tempfile::tempdir() {
            Ok(root) => root,
            Err(error) => panic!("could not create test directory: {error}"),
        };
        let init = Command::new("git")
            .arg("-C")
            .arg(root.path())
            .args(["init", "-b", "main"])
            .output();
        match init {
            Ok(output) if output.status.success() => {}
            Ok(output) => panic!(
                "git init failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ),
            Err(error) => panic!("git init failed: {error}"),
        }
        run_git(root.path(), &["config", "user.name", "Test"]);
        run_git(root.path(), &["config", "user.email", "test@example.com"]);
        if let Err(error) = fs::write(root.path().join("README.md"), "hello") {
            panic!("could not create test file: {error}");
        }
        run_git(root.path(), &["add", "README.md"]);
        run_git(root.path(), &["commit", "-m", "initial"]);
        let root_path = root.path().to_string_lossy().into_owned();
        let result = match list_git_refs(
            &root_path,
            "",
            0,
            100,
            false,
            "all",
            std::slice::from_ref(&root_path),
        ) {
            Ok(result) => result,
            Err(error) => panic!("ref listing failed: {error}"),
        };
        assert_eq!(result.get("isRepo").and_then(Value::as_bool), Some(true));
        let refs = result.get("refs").and_then(Value::as_array);
        assert!(refs.is_some());
        let first_ref = match refs.and_then(|refs| refs.first()) {
            Some(first_ref) => first_ref,
            None => panic!("expected the initialized branch to be listed"),
        };
        assert_eq!(first_ref.get("name").and_then(Value::as_str), Some("main"));
        assert_eq!(
            first_ref.get("current").and_then(Value::as_bool),
            Some(true)
        );
        assert!(result.get("nextCursor").is_some());
        assert!(result.get("totalCount").is_some());
    }

    #[cfg(unix)]
    #[test]
    fn command_timeout_kills_stalled_child_promptly() {
        use super::run_command_with_timeout;
        use std::time::{Duration, Instant};

        let mut cmd = Command::new("sleep");
        cmd.arg("10");
        let started = Instant::now();
        let result = run_command_with_timeout(cmd, Duration::from_millis(50));
        let elapsed = started.elapsed();

        assert!(result.is_err(), "expected timeout error");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected stalled child to be killed promptly, took {elapsed:?}"
        );
    }

    #[test]
    fn command_output_exceeding_limit_is_rejected() {
        use super::run_command_with_timeout_and_limit;
        use std::time::Duration;

        let mut cmd = Command::new("git");
        cmd.arg("--help");
        let result = run_command_with_timeout_and_limit(cmd, Duration::from_secs(5), 32);
        match result {
            Err(msg) => assert!(
                msg.contains("exceeded 32 byte limit"),
                "unexpected error message: {msg}"
            ),
            Ok(output) => panic!(
                "expected byte limit error, got {} stdout bytes",
                output.stdout.len()
            ),
        }
    }

    #[cfg(unix)]
    #[test]
    fn command_timeout_kills_process_group_grandchild_holding_stdout_open() {
        use super::run_command_with_timeout_and_limit;
        use std::time::{Duration, Instant};

        let mut cmd = Command::new("sh");
        cmd.args(["-c", "sleep 10 & wait"]);
        let started = Instant::now();
        let result = run_command_with_timeout_and_limit(cmd, Duration::from_millis(50), 1024);
        let elapsed = started.elapsed();

        assert!(result.is_err(), "expected timeout error");
        assert!(
            elapsed < Duration::from_secs(2),
            "expected process group grandchild to be killed promptly without hanging reader join, took {elapsed:?}"
        );
    }
}
