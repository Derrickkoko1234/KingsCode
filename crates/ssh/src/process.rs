//! Bounded OpenSSH subprocess execution and error reporting.

use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

use crate::SshError;

pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) fn io_error(action: &'static str, source: std::io::Error) -> SshError {
    SshError::Io { action, source }
}

pub(crate) async fn run(
    mut command: Command,
    action: &'static str,
    duration: Duration,
    input: Option<&[u8]>,
) -> Result<Output, SshError> {
    command
        .kill_on_drop(true)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Err(io_error(action, error)),
    };
    let stdin = child.stdin.take();
    let (output, written) = match timeout(duration, async {
        tokio::join!(child.wait_with_output(), async {
            if let (Some(mut stdin), Some(input)) = (stdin, input) {
                return stdin.write_all(input).await;
            }
            Ok(())
        })
    })
    .await
    {
        Ok(results) => results,
        Err(_) => return Err(SshError::Timeout(action)),
    };
    let output = match output {
        Ok(output) => output,
        Err(error) => return Err(io_error(action, error)),
    };
    if output.status.success()
        && let Err(error) = written
    {
        return Err(io_error(action, error));
    }
    Ok(output)
}

pub(crate) fn checked(output: Output, action: &'static str) -> Result<Output, SshError> {
    if output.status.success() {
        return Ok(output);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    Err(SshError::Command {
        action,
        detail: if detail.is_empty() {
            output.status.to_string()
        } else {
            detail.chars().take(4000).collect()
        },
    })
}
