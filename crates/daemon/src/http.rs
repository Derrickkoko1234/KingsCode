//! HTTP endpoints for environment discovery, daemon health, system metadata, and environment probes.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use kingscode_protocol::{EnvHealth, SystemInfo};
use serde_json::{Value, json};

use crate::DaemonState;

fn map_platform_os(os: &str) -> &'static str {
    if os.eq_ignore_ascii_case("macos") || os.eq_ignore_ascii_case("darwin") {
        "darwin"
    } else if os.eq_ignore_ascii_case("windows") || os.eq_ignore_ascii_case("win32") {
        "windows"
    } else if os.eq_ignore_ascii_case("linux") {
        "linux"
    } else {
        "unknown"
    }
}

fn map_platform_arch(arch: &str) -> &'static str {
    if arch.eq_ignore_ascii_case("aarch64") || arch.eq_ignore_ascii_case("arm64") {
        "arm64"
    } else if arch.eq_ignore_ascii_case("x86_64")
        || arch.eq_ignore_ascii_case("x64")
        || arch.eq_ignore_ascii_case("amd64")
    {
        "x64"
    } else {
        "other"
    }
}

/// Returns the T3-compatible environment descriptor for `GET /.well-known/t3/environment`.
pub async fn environment_descriptor_handler(State(state): State<Arc<DaemonState>>) -> Json<Value> {
    let info = state.system_info();
    let trimmed_version = info.version.trim();
    let server_version = if trimmed_version.is_empty() {
        "0.1.0"
    } else {
        trimmed_version
    };

    Json(json!({
        "environmentId": info.environment_id,
        "label": "KingsCode Local",
        "platform": {
            "os": map_platform_os(&info.os),
            "arch": map_platform_arch(&info.arch),
            "machine": "desktop",
        },
        "serverVersion": server_version,
        "orchestrationProtocolVersion": 2,
        "capabilities": {
            "repositoryIdentity": false,
            "connectionProbe": true,
            "threadStop": true,
        },
    }))
}

pub async fn health_handler() -> Json<Value> {
    Json(json!({ "ok": true }))
}

pub async fn system_info_handler(State(state): State<Arc<DaemonState>>) -> Json<SystemInfo> {
    Json(state.system_info())
}

pub async fn env_health_handler(State(state): State<Arc<DaemonState>>) -> Json<EnvHealth> {
    Json(state.env_resolver.current_health())
}

#[cfg(feature = "test-bootstrap")]
pub async fn test_bootstrap_handler(
    State(state): State<Arc<DaemonState>>,
) -> Json<kingscode_protocol::DaemonBootstrap> {
    Json(state.bootstrap())
}
