//! Hardened Git CLI runner with non-interactive env, per-repo write locking,
//! strict branch/ref validation, bounded output capture, and timeouts.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::GitError;

const MAX_GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_GIT_READ_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_GIT_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// Prevents Windows from opening a visible console window for spawned CLI processes.
/// No-op on non-Windows targets.
pub fn hide_console_window(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Terminates `pid` and its entire child process tree on Windows without flashing a console window.
#[cfg(windows)]
pub async fn kill_windows_process_tree(pid: u32) {
    let mut cmd = Command::new("taskkill");
    hide_console_window(&mut cmd);
    let _ = cmd
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
}

/// Non-blocking variant of [`kill_windows_process_tree`] for synchronous cancel hooks.
#[cfg(windows)]
pub fn spawn_kill_windows_process_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("taskkill");
    cmd.creation_flags(CREATE_NO_WINDOW)
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = cmd.spawn();
}

const ALLOWED_INHERITED_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "SSH_AUTH_SOCK",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    // Git for Windows needs these to find its config, temp files, and to use sockets/DNS.
    #[cfg(windows)]
    "SystemRoot",
    #[cfg(windows)]
    "USERPROFILE",
    #[cfg(windows)]
    "APPDATA",
    #[cfg(windows)]
    "LOCALAPPDATA",
    #[cfg(windows)]
    "TEMP",
    #[cfg(windows)]
    "TMP",
    #[cfg(windows)]
    "HOMEDRIVE",
    #[cfg(windows)]
    "HOMEPATH",
    #[cfg(windows)]
    "ProgramData",
    #[cfg(windows)]
    "PATHEXT",
    #[cfg(windows)]
    "ComSpec",
];

#[derive(Debug, Clone)]
pub struct GitOutput {
    pub status_code: i32,
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

impl GitOutput {
    pub fn stdout_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }

    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Raw output of an unlocked Git invocation: undecoded bytes plus the numeric exit code
/// (`None` when the process was terminated by a signal).
#[derive(Debug, Clone)]
pub struct RawGitOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,
    pub truncated: bool,
}

impl RawGitOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }

    pub fn stderr_lossy(&self) -> String {
        String::from_utf8_lossy(&self.stderr).into_owned()
    }
}

/// Converts a single path printed by Git (trailing newline allowed) into a `PathBuf`,
/// preserving non-UTF-8 bytes on Unix. Returns `None` for empty output.
pub(crate) fn path_from_git_stdout(stdout: &[u8]) -> Option<PathBuf> {
    let trimmed = stdout.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    Some(path_from_bytes(trimmed))
}

/// Converts raw path bytes emitted by Git into a `PathBuf` (lossless on Unix).
#[cfg(unix)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

/// Converts raw path bytes emitted by Git into a `PathBuf` (lossy off Unix).
#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn describe_args<S: AsRef<OsStr>>(args: &[S]) -> String {
    args.iter()
        .map(|arg| arg.as_ref().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), std::io::Error> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut truncated = false;
    loop {
        let n = match reader.read(&mut chunk).await {
            Ok(n) => n,
            Err(err) => return Err(err),
        };
        if n == 0 {
            break;
        }
        let read_slice = match chunk.get(..n) {
            Some(s) => s,
            None => break,
        };
        if buf.len() < max_bytes {
            let remaining = max_bytes.saturating_sub(buf.len());
            let take = n.min(remaining);
            if let Some(part) = read_slice.get(..take) {
                buf.extend_from_slice(part);
            }
            if take < n {
                truncated = true;
            }
        } else {
            truncated = true;
        }
    }
    Ok((buf, truncated))
}

struct ExecutedGit {
    exit_code: Option<i32>,
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    truncated: bool,
}

/// Coordinates Git CLI invocations across repositories.
pub struct GitRunner {
    repo_locks: Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>,
}

impl Default for GitRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl GitRunner {
    pub fn new() -> Self {
        Self {
            repo_locks: Mutex::new(HashMap::new()),
        }
    }

    /// Resolves the per-repository lock key: the canonical `--git-common-dir`, so every linked
    /// worktree of one repository shares a single mutation mutex. Falls back to canonical `cwd`.
    async fn repo_lock_key(&self, cwd: &Path) -> PathBuf {
        let canonical_cwd = match dunce::canonicalize(cwd) {
            Ok(p) => p,
            Err(_) => cwd.to_path_buf(),
        };
        let empty_env = BTreeMap::new();
        let output = self
            .execute(
                &canonical_cwd,
                &empty_env,
                &["--no-optional-locks", "rev-parse", "--git-common-dir"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
                &[],
                false,
            )
            .await;
        let Ok(output) = output else {
            return canonical_cwd;
        };
        if !output.success {
            return canonical_cwd;
        }
        let Some(common_dir) = path_from_git_stdout(&output.stdout) else {
            return canonical_cwd;
        };
        let absolute = if common_dir.is_absolute() {
            common_dir
        } else {
            canonical_cwd.join(common_dir)
        };
        match dunce::canonicalize(&absolute) {
            Ok(p) => p,
            Err(_) => canonical_cwd,
        }
    }

    async fn lock_for_repo(&self, cwd: &Path) -> Arc<AsyncMutex<()>> {
        let key = self.repo_lock_key(cwd).await;
        let mut guard = self.repo_locks.lock();
        if let Some(lock) = guard.get(&key) {
            return Arc::clone(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        guard.insert(key, Arc::clone(&lock));
        lock
    }

    /// Acquires the repository mutation mutex for a multi-step Git transaction (checkpoints,
    /// rollback). While held, issue commands only via `run_raw_unlocked`: `run` with
    /// `read_only == false` would wait on this same lock and deadlock.
    pub async fn lock_repo(&self, cwd: &Path) -> OwnedMutexGuard<()> {
        self.lock_for_repo(cwd).await.lock_owned().await
    }

    /// Runs `git` without taking the repository mutex and returns raw bytes plus exit code.
    ///
    /// Always sets `GIT_LITERAL_PATHSPECS=1` and `GIT_TERMINAL_PROMPT=0` (plus
    /// `GIT_OPTIONAL_LOCKS=0` when `read_only`); these override anything in `extra_env`.
    /// Callers performing writes must already hold `lock_repo`.
    pub(crate) async fn run_raw_unlocked<S: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[S],
        stdin_bytes: Option<&[u8]>,
        extra_env: &[(&str, &OsStr)],
        read_only: bool,
        timeout: Duration,
    ) -> Result<RawGitOutput, GitError> {
        self.execute_raw(cwd, args, stdin_bytes, extra_env, read_only, timeout, true)
            .await
    }

    /// Runs read-only `git check-ignore --no-index -z --stdin` with `stdin_paths`.
    ///
    /// `check-ignore` rejects every pathspec magic, including `GIT_LITERAL_PATHSPECS`, so this is
    /// the one command run without it. Callers must prefix each path with `./` so names such
    /// as `:!keep` or `:(top)x` cannot be parsed as magic; Git echoes matches back verbatim.
    pub(crate) async fn run_check_ignore_unlocked(
        &self,
        cwd: &Path,
        stdin_paths: &[u8],
        timeout: Duration,
    ) -> Result<RawGitOutput, GitError> {
        self.execute_raw(
            cwd,
            &["check-ignore", "--no-index", "-z", "--stdin"],
            Some(stdin_paths),
            &[],
            true,
            timeout,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_raw<S: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        args: &[S],
        stdin_bytes: Option<&[u8]>,
        extra_env: &[(&str, &OsStr)],
        read_only: bool,
        timeout: Duration,
        literal_pathspecs: bool,
    ) -> Result<RawGitOutput, GitError> {
        let empty_env = BTreeMap::new();
        match self
            .execute(
                cwd,
                &empty_env,
                args,
                read_only,
                timeout,
                stdin_bytes,
                extra_env,
                literal_pathspecs,
            )
            .await
        {
            Ok(out) => Ok(RawGitOutput {
                stdout: out.stdout,
                stderr: out.stderr,
                exit_code: out.exit_code,
                truncated: out.truncated,
            }),
            Err(err) => Err(err),
        }
    }

    /// Executes a `git` command in `cwd` using sanitized non-interactive environment variables.
    pub async fn run(
        &self,
        cwd: &Path,
        base_env: &BTreeMap<String, String>,
        args: &[&str],
        read_only: bool,
        timeout: Duration,
        stdin_bytes: Option<&[u8]>,
    ) -> Result<GitOutput, GitError> {
        let repo_lock = if read_only {
            None
        } else {
            Some(self.lock_for_repo(cwd).await)
        };
        let _write_guard = match repo_lock {
            Some(ref lock) => Some(lock.lock().await),
            None => None,
        };
        match self
            .execute(
                cwd,
                base_env,
                args,
                read_only,
                timeout,
                stdin_bytes,
                &[],
                false,
            )
            .await
        {
            Ok(out) => Ok(GitOutput {
                status_code: match out.exit_code {
                    Some(code) => code,
                    None => -1,
                },
                success: out.success,
                stdout: out.stdout,
                stderr: out.stderr,
                truncated: out.truncated,
            }),
            Err(err) => Err(err),
        }
    }

    pub(crate) fn apply_sanitized_env(cmd: &mut Command, base_env: &BTreeMap<String, String>) {
        cmd.env_clear();
        for key in ALLOWED_INHERITED_ENV_KEYS {
            if let Some(val) = base_env.get(*key) {
                cmd.env(key, val);
            } else if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        cmd.env("GIT_ASKPASS", "");
        cmd.env("SSH_ASKPASS", "");
        cmd.env("LC_ALL", "C");
    }

    /// Spawns `git -C <cwd> <args>` with a sanitized environment and bounded output capture.
    #[allow(clippy::too_many_arguments)]
    async fn execute<S: AsRef<OsStr>>(
        &self,
        cwd: &Path,
        base_env: &BTreeMap<String, String>,
        args: &[S],
        read_only: bool,
        timeout: Duration,
        stdin_bytes: Option<&[u8]>,
        extra_env: &[(&str, &OsStr)],
        literal_pathspecs: bool,
    ) -> Result<ExecutedGit, GitError> {
        let mut cmd = Command::new("git");
        hide_console_window(&mut cmd);
        cmd.arg("-C").arg(cwd).args(args);
        Self::apply_sanitized_env(&mut cmd, base_env);
        for (key, val) in extra_env {
            cmd.env(key, val);
        }
        if literal_pathspecs {
            cmd.env("GIT_LITERAL_PATHSPECS", "1");
        }
        if read_only {
            cmd.env("GIT_OPTIONAL_LOCKS", "0");
        }
        cmd.stdin(if stdin_bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => return Err(GitError::Io(format!("spawn git: {err}"))),
        };

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_task = tokio::spawn(async move {
            match stdout_pipe {
                Some(pipe) => read_bounded(pipe, MAX_GIT_OUTPUT_BYTES).await,
                None => Ok((Vec::new(), false)),
            }
        });
        let stderr_task = tokio::spawn(async move {
            match stderr_pipe {
                Some(pipe) => read_bounded(pipe, MAX_GIT_OUTPUT_BYTES).await,
                None => Ok((Vec::new(), false)),
            }
        });

        // Feed stdin only after the output readers are running: Git may stream output while
        // still consuming stdin (e.g. `check-ignore --stdin`), and full pipes would deadlock.
        if let Some(input) = stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            let write_res = tokio::time::timeout(timeout, stdin.write_all(input)).await;
            drop(stdin);
            let write_err = match write_res {
                Ok(Ok(())) => None,
                Ok(Err(err)) => Some(format!("write git stdin: {err}")),
                Err(_) => Some(format!(
                    "git {} timed out writing stdin after {}ms",
                    describe_args(args),
                    timeout.as_millis()
                )),
            };
            if let Some(message) = write_err {
                #[cfg(windows)]
                if let Some(pid) = child.id() {
                    kill_windows_process_tree(pid).await;
                }
                let _ = child.kill().await;
                return Err(GitError::Io(message));
            }
        }

        let wait_res = tokio::time::timeout(timeout, child.wait()).await;
        let status = match wait_res {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => return Err(GitError::Io(format!("wait git: {err}"))),
            Err(_) => {
                #[cfg(windows)]
                if let Some(pid) = child.id() {
                    kill_windows_process_tree(pid).await;
                }
                let _ = child.kill().await;
                return Err(GitError::Timeout(format!(
                    "git {} timed out after {}ms",
                    describe_args(args),
                    timeout.as_millis()
                )));
            }
        };

        let (stdout, out_trunc) = match stdout_task.await {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(GitError::Io(format!("read git stdout: {err}"))),
            Err(err) => return Err(GitError::Io(format!("join stdout reader: {err}"))),
        };
        let (stderr, err_trunc) = match stderr_task.await {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => return Err(GitError::Io(format!("read git stderr: {err}"))),
            Err(err) => return Err(GitError::Io(format!("join stderr reader: {err}"))),
        };

        Ok(ExecutedGit {
            exit_code: status.code(),
            success: status.success(),
            stdout,
            stderr,
            truncated: out_trunc || err_trunc,
        })
    }

    pub async fn run_ok(
        &self,
        cwd: &Path,
        base_env: &BTreeMap<String, String>,
        args: &[&str],
        read_only: bool,
        timeout: Duration,
    ) -> Result<GitOutput, GitError> {
        let out = match self
            .run(cwd, base_env, args, read_only, timeout, None)
            .await
        {
            Ok(o) => o,
            Err(err) => return Err(err),
        };
        if !out.success {
            let err_msg = out.stderr_lossy().trim().to_string();
            let detail = if err_msg.is_empty() {
                format!("git {} exited with {}", args.join(" "), out.status_code)
            } else {
                err_msg
            };
            return Err(GitError::CommandFailed(detail));
        }
        Ok(out)
    }

    /// Validates a branch/ref name structurally and via `git check-ref-format --branch`.
    pub async fn validate_branch_name(
        &self,
        cwd: &Path,
        base_env: &BTreeMap<String, String>,
        raw_name: &str,
    ) -> Result<String, GitError> {
        let trimmed = raw_name.trim();
        if trimmed.is_empty()
            || trimmed.len() > 255
            || trimmed.starts_with('-')
            || trimmed.starts_with('/')
            || trimmed.ends_with('/')
            || trimmed.ends_with('.')
            || trimmed.ends_with(".lock")
            || trimmed.contains("..")
            || trimmed.contains("@{")
            || trimmed.chars().any(|c| {
                c.is_control()
                    || c.is_whitespace()
                    || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
            })
        {
            return Err(GitError::InvalidRef(format!(
                "invalid branch name '{trimmed}'"
            )));
        }
        let res = match self
            .run(
                cwd,
                base_env,
                &["check-ref-format", "--branch", trimmed],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
        {
            Ok(r) => r,
            Err(err) => return Err(err),
        };
        if !res.success {
            return Err(GitError::InvalidRef(format!(
                "git rejected branch name '{trimmed}'"
            )));
        }
        Ok(trimmed.to_string())
    }

    /// Returns canonical repository top-level directory (`--show-toplevel`) if `cwd` is a repo.
    pub async fn repo_root(
        &self,
        cwd: &Path,
        base_env: &BTreeMap<String, String>,
    ) -> Result<PathBuf, GitError> {
        let out = match self
            .run(
                cwd,
                base_env,
                &["rev-parse", "--show-toplevel"],
                true,
                DEFAULT_GIT_READ_TIMEOUT,
                None,
            )
            .await
        {
            Ok(o) => o,
            Err(err) => return Err(err),
        };
        if !out.success {
            return Err(GitError::NotARepository(cwd.display().to_string()));
        }
        let raw = out.stdout_lossy().trim().to_string();
        if raw.is_empty() {
            return Err(GitError::NotARepository(cwd.display().to_string()));
        }
        match dunce::canonicalize(&raw) {
            Ok(p) => Ok(p),
            Err(_) => Ok(PathBuf::from(raw)),
        }
    }
}
