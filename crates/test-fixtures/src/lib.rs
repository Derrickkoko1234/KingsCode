//! Shared test helper locating/building fixture binaries for integration tests.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// A valid 1x1 PNG, base64-encoded: the image the fake agents return from `trigger_tool_images`.
pub const TINY_PNG_BASE64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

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

/// Calls `tool` on a KingsCode MCP server over plain HTTP, as an agent would, and returns
/// `"<http status> <response body>"` (or a short failure note). `authorization` is the full
/// header value (`Bearer ...`); `arguments` is a JSON object as text.
pub fn call_mcp_tool(url: &str, authorization: &str, tool: &str, arguments: &str) -> String {
    use std::io::{Read, Write};

    let Some((host, path)) = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
    else {
        return "unsupported mcp url".to_string();
    };
    let arguments: serde_json::Value = match serde_json::from_str(arguments) {
        Ok(value) => value,
        Err(_) => serde_json::Value::Null,
    };
    let body = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments }
    })
    .to_string();
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAuthorization: {authorization}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let Ok(mut stream) = std::net::TcpStream::connect(host) else {
        return "could not connect".to_string();
    };
    if stream.write_all(request.as_bytes()).is_err() {
        return "could not send".to_string();
    }
    let mut response = String::new();
    if stream.read_to_string(&mut response).is_err() {
        return "could not read".to_string();
    }
    let status = response
        .split_whitespace()
        .nth(1)
        .map_or("?", |status| status);
    let body = response.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    format!("{status} {body}")
}
