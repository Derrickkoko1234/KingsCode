//! Hardened Git CLI runner with non-interactive env, per-repo write locking,
//! strict branch/ref validation, bounded output capture, and timeouts.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;

use crate::GitError;

const MAX_GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
pub const DEFAULT_GIT_READ_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_GIT_WRITE_TIMEOUT: Duration = Duration::from_secs(60);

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

    fn lock_for_repo(&self, cwd: &Path) -> Arc<AsyncMutex<()>> {
        let key = match dunce::canonicalize(cwd) {
            Ok(p) => p,
            Err(_) => cwd.to_path_buf(),
        };
        let mut guard = self.repo_locks.lock();
        if let Some(lock) = guard.get(&key) {
            return Arc::clone(lock);
        }
        let lock = Arc::new(AsyncMutex::new(()));
        guard.insert(key, Arc::clone(&lock));
        lock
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
            Some(self.lock_for_repo(cwd))
        };
        let _write_guard = match repo_lock {
            Some(ref lock) => Some(lock.lock().await),
            None => None,
        };

        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(cwd).args(args);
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

        if let Some(input) = stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            if let Err(err) = stdin.write_all(input).await {
                let _ = child.kill().await;
                return Err(GitError::Io(format!("write git stdin: {err}")));
            }
            drop(stdin);
        }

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

        let wait_res = tokio::time::timeout(timeout, child.wait()).await;
        let status = match wait_res {
            Ok(Ok(status)) => status,
            Ok(Err(err)) => return Err(GitError::Io(format!("wait git: {err}"))),
            Err(_) => {
                let _ = child.kill().await;
                return Err(GitError::Timeout(format!(
                    "git {} timed out after {}ms",
                    args.join(" "),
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

        let status_code = match status.code() {
            Some(code) => code,
            None => -1,
        };
        Ok(GitOutput {
            status_code,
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
        let out = match self.run(cwd, base_env, args, read_only, timeout, None).await {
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
            || trimmed
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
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
