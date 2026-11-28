//! Shared test helper locating/building the `fake-acp-agent` fixture binary.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

static BUILD_ONCE: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// Ensures `fake-acp-agent` is compiled in the workspace target directory
/// and returns its executable path.
pub fn fake_acp_agent_bin_path() -> Result<PathBuf, String> {
    let result = BUILD_ONCE.get_or_init(|| {
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let Some(workspace_root) = manifest_dir.parent().and_then(|p| p.parent()) else {
            return Err("failed to resolve workspace root".to_string());
        };
        let status = match Command::new("cargo")
            .args([
                "build",
                "-p",
                "kingscode-test-fixtures",
                "--bin",
                "fake-acp-agent",
            ])
            .current_dir(workspace_root)
            .status()
        {
            Ok(status) => status,
            Err(err) => return Err(format!("failed to invoke cargo build for fixture: {err}")),
        };
        if !status.success() {
            return Err(format!("cargo build fake-acp-agent failed with {status}"));
        }
        let target_dir = match std::env::var_os("CARGO_TARGET_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => workspace_root.join("target"),
        };
        let exe_name = if cfg!(windows) {
            "fake-acp-agent.exe"
        } else {
            "fake-acp-agent"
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
