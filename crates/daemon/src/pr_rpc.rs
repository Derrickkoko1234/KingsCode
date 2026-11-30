//! RPCs behind the pull request and issue pages: `gh.run` runs one vetted GitHub CLI command in a
//! project checkout (the client maps its JSON), and `thread.set_links` stores the pull requests
//! and issues linked to a thread.

use std::collections::HashMap;
use std::sync::Arc;

use kingscode_git::GitError;
use kingscode_protocol::{
    GhRunParams, GhRunResult, RpcError, ThreadSetLinksParams, ThreadSetLinksResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::DaemonState;

/// Error code for a missing `gh`, so the client can say "install gh" rather than "it failed".
pub const GH_MISSING_CODE: &str = "gh_missing";

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    match serde_json::from_value(params) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "invalid_params".to_string(),
            message: format!("Invalid RPC params: {err}"),
        }),
    }
}

fn serialize_result<T: Serialize>(value: T) -> Result<Value, RpcError> {
    match serde_json::to_value(value) {
        Ok(val) => Ok(val),
        Err(err) => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("Failed to serialize RPC result: {err}"),
        }),
    }
}

fn map_gh_error(err: GitError) -> RpcError {
    match err {
        GitError::NotFound(message) => RpcError {
            code: GH_MISSING_CODE.to_string(),
            message,
        },
        other => crate::git_rpc::map_git_error(other),
    }
}

/// Handles `gh.run` and `thread.set_links`.
pub(crate) async fn dispatch_pr_rpc(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    match method {
        "gh.run" => {
            let parsed: GhRunParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            let cwd = match crate::git_rpc::authorize_cwd(state, &parsed.cwd).await {
                Ok(path) => path,
                Err(e) => return Err(e),
            };
            let env_map: HashMap<String, String> =
                state.env_resolver.current_env().into_iter().collect();
            match kingscode_git::run_gh_cli(&cwd, &env_map, &parsed.args, parsed.stdin.as_deref())
                .await
            {
                Ok(output) => serialize_result(GhRunResult {
                    success: output.success,
                    stdout: output.stdout,
                    stderr: output.stderr,
                }),
                Err(err) => Err(map_gh_error(err)),
            }
        }
        "thread.set_links" => {
            let parsed: ThreadSetLinksParams = match parse_params(params) {
                Ok(p) => p,
                Err(e) => return Err(e),
            };
            match state
                .store
                .set_thread_links(&parsed.thread_id, parsed.pull_requests, parsed.issues)
                .await
            {
                Ok(thread) => serialize_result(ThreadSetLinksResult { thread }),
                Err(err) => Err(crate::ws::map_core_error(err)),
            }
        }
        other => Err(RpcError {
            code: "method_not_found".to_string(),
            message: format!("Unknown RPC method '{other}'"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_gh_has_its_own_code() {
        assert_eq!(
            map_gh_error(GitError::NotFound("no gh".to_string())).code,
            GH_MISSING_CODE
        );
        assert_eq!(
            map_gh_error(GitError::InvalidInput("bad".to_string())).code,
            "invalid_params"
        );
    }
}
