//! Shared test helper locating/building fixture binaries for integration tests.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

static ACP_BUILD_ONCE: OnceLock<Result<PathBuf, String>> = OnceLock::new();
static CLAUDE_BUILD_ONCE: OnceLock<Result<PathBuf, String>> = OnceLock::new();

fn build_fixture_bin(
    once: &OnceLock<Result<PathBuf, String>>,
    bin_name: &str,
) -> Result<PathBuf, String> {
    let result = once.get_or_init(|| {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let Some(workspace_root) = manifest_dir.parent().and_then(|p| p.parent()) else {
            return Err("failed to resolve workspace root".to_string());
        };
        let status = match Command::new("cargo")
            .args(["build", "-p", "kingscode-test-fixtures", "--bin", bin_name])
            .current_dir(workspace_root)
            .status()
        {
            Ok(status) => status,
            Err(err) => return Err(format!("failed to invoke cargo build for fixture: {err}")),
        };
        if !status.success() {
            return Err(format!("cargo build {bin_name} failed with {status}"));
        }
        let target_dir = match std::env::var_os("CARGO_TARGET_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => workspace_root.join("target"),
        };
        let exe_name = if cfg!(windows) {
            format!("{bin_name}.exe")
        } else {
            bin_name.to_string()
        };
        let bin_path = target_dir.join("debug").join(exe_name);
        if !bin_path.is_file() {
            return Err(format!(
                "expected built fixture binary at {}",
                bin_path.display()
            ));
        }
        Ok(bin_path)
    });

    result.clone()
}

/// Ensures `fake-acp-agent` is compiled in the workspace target directory
/// and returns its executable path.
pub fn fake_acp_agent_bin_path() -> Result<PathBuf, String> {
    build_fixture_bin(&ACP_BUILD_ONCE, "fake-acp-agent")
}

/// Ensures `fake-claude-cli` is compiled in the workspace target directory
/// and returns its executable path.
pub fn fake_claude_cli_bin_path() -> Result<PathBuf, String> {
    build_fixture_bin(&CLAUDE_BUILD_ONCE, "fake-claude-cli")
}
