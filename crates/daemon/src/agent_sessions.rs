//! `agent_sessions.scan` and `agent_sessions.import`: find the workspaces where the user ran the
//! Claude Code or Codex CLI outside KingsCode, and import a project's sessions as threads that
//! resume the same CLI conversation on their next turn.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use kingscode_agents::codex::is_codex_cli_command;
use kingscode_agents::session_import::{
    DiscoveredSession, ParsedSession, SessionRoots, SessionSource, discover_sessions,
    normalize_workspace_path, parse_session,
};
use kingscode_core::session_import::ImportSessionRequest;
use kingscode_protocol::{AppSettings, ProviderKind, RpcError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::warn;

use crate::DaemonState;
use crate::ws::map_core_error;

/// Error code for a project whose folder changed since the client scanned it.
pub const PROJECT_CHANGED_CODE: &str = "agent_sessions_project_changed";

/// One import at a time, so two clicks cannot import a session twice.
static IMPORT_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    path: String,
    title: String,
    project_id: Option<String>,
    sources: Vec<&'static str>,
    /// Sessions in this workspace not yet imported.
    thread_count: usize,
    last_active_at_ms: Option<i64>,
    already_imported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanResult {
    candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportParams {
    project_id: String,
    #[serde(default)]
    expected_workspace_root: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResult {
    imported_count: usize,
    skipped_count: usize,
}

pub(crate) fn handles(method: &str) -> bool {
    matches!(method, "agent_sessions.scan" | "agent_sessions.import")
}

pub(crate) async fn dispatch(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let result = match method {
        "agent_sessions.scan" => match scan(state).await {
            Ok(result) => serde_json::to_value(result),
            Err(err) => return Err(err),
        },
        "agent_sessions.import" => {
            let parsed: ImportParams = match serde_json::from_value(params) {
                Ok(parsed) => parsed,
                Err(err) => {
                    return Err(RpcError {
                        code: "invalid_params".to_string(),
                        message: format!("Invalid RPC params: {err}"),
                    });
                }
            };
            match import(state, parsed).await {
                Ok(result) => serde_json::to_value(result),
                Err(err) => return Err(err),
            }
        }
        other => {
            return Err(RpcError {
                code: "method_not_found".to_string(),
                message: format!("Unknown method '{other}'"),
            });
        }
    };
    match result {
        Ok(value) => Ok(value),
        Err(err) => Err(internal(format!("Failed to serialize RPC result: {err}"))),
    }
}

fn internal(message: String) -> RpcError {
    RpcError {
        code: "internal_error".to_string(),
        message,
    }
}

async fn discover() -> Result<Vec<DiscoveredSession>, RpcError> {
    match tokio::task::spawn_blocking(|| discover_sessions(&SessionRoots::from_env())).await {
        Ok(sessions) => Ok(sessions),
        Err(err) => Err(internal(format!("session scan failed: {err}"))),
    }
}

async fn scan(state: &Arc<DaemonState>) -> Result<ScanResult, RpcError> {
    let sessions = match discover().await {
        Ok(sessions) => sessions,
        Err(err) => return Err(err),
    };
    let imported = match state.store.provider_session_ids().await {
        Ok(ids) => ids,
        Err(err) => return Err(map_core_error(err)),
    };
    let projects = match state.store.list_projects().await {
        Ok(projects) => projects,
        Err(err) => return Err(map_core_error(err)),
    };
    let project_ids: BTreeMap<String, String> = projects
        .into_iter()
        .map(|project| (normalize_workspace_path(&project.root_path), project.id))
        .collect();
    let candidates = group_candidates(&sessions, &imported, &project_ids, |path| {
        Path::new(path).is_dir()
    });
    Ok(ScanResult { candidates })
}

/// One candidate per workspace folder that still exists, newest activity first.
fn group_candidates(
    sessions: &[DiscoveredSession],
    imported: &HashSet<String>,
    project_ids: &BTreeMap<String, String>,
    exists: impl Fn(&str) -> bool,
) -> Vec<Candidate> {
    let mut groups: BTreeMap<&str, Vec<&DiscoveredSession>> = BTreeMap::new();
    for session in sessions {
        groups
            .entry(session.cwd.as_str())
            .or_default()
            .push(session);
    }
    let mut candidates: Vec<Candidate> = groups
        .into_iter()
        .filter(|(path, _)| exists(path))
        .map(|(path, group)| {
            let sources: BTreeSet<&'static str> = group
                .iter()
                .map(|session| session.source.contract_name())
                .collect();
            let thread_count = group
                .iter()
                .filter(|session| !imported.contains(&session.session_id))
                .count();
            let project_id = project_ids.get(path).cloned();
            let title = match Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
            {
                Some(name) => name.to_string(),
                None => path.to_string(),
            };
            Candidate {
                path: path.to_string(),
                title,
                already_imported: project_id.is_some() && thread_count == 0,
                project_id,
                sources: sources.into_iter().collect(),
                thread_count,
                last_active_at_ms: group.iter().filter_map(|session| session.modified_ms).max(),
            }
        })
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.last_active_at_ms));
    candidates
}

/// The agent an imported session's thread runs on: the default agent when it fits, else the
/// first enabled agent of the right kind.
fn agent_for(settings: &AppSettings, source: SessionSource) -> Option<String> {
    let fits = |agent: &&kingscode_protocol::AcpAgentConfig| {
        agent.enabled
            && match source {
                SessionSource::Claude => agent.provider == ProviderKind::ClaudeCode,
                SessionSource::Codex => is_codex_cli_command(&agent.command),
            }
    };
    let first = settings
        .acp_agents
        .iter()
        .find(fits)
        .map(|agent| agent.id.clone());
    match settings
        .acp_agents
        .iter()
        .filter(fits)
        .find(|agent| agent.id == settings.default_agent_id)
    {
        Some(agent) => Some(agent.id.clone()),
        None => first.or_else(|| match source {
            // The Codex ACP adapter resumes Codex threads by the same id.
            SessionSource::Codex => settings
                .acp_agents
                .iter()
                .find(|agent| agent.enabled && agent.id == "codex-acp")
                .map(|agent| agent.id.clone()),
            SessionSource::Claude => None,
        }),
    }
}

async fn import(state: &Arc<DaemonState>, params: ImportParams) -> Result<ImportResult, RpcError> {
    let _guard = IMPORT_LOCK.lock().await;
    let project = match state.store.get_project(&params.project_id).await {
        Ok(project) => project,
        Err(err) => return Err(map_core_error(err)),
    };
    let root = normalize_workspace_path(&project.root_path);
    if let Some(expected) = params.expected_workspace_root.as_deref()
        && normalize_workspace_path(expected) != root
    {
        return Err(RpcError {
            code: PROJECT_CHANGED_CODE.to_string(),
            message: format!(
                "Project '{}' changed directories. Scan for projects again before importing history.",
                project.id
            ),
        });
    }
    let settings = match state.store.get_settings().await {
        Ok(settings) => settings,
        Err(err) => return Err(map_core_error(err)),
    };
    let sessions = match discover().await {
        Ok(sessions) => sessions,
        Err(err) => return Err(err),
    };
    let mut imported_ids = match state.store.provider_session_ids().await {
        Ok(ids) => ids,
        Err(err) => return Err(map_core_error(err)),
    };
    let mut result = ImportResult {
        imported_count: 0,
        skipped_count: 0,
    };
    // Oldest first, so the newest session ends up on top of the thread list.
    for session in sessions.into_iter().rev() {
        if session.cwd != root || imported_ids.contains(&session.session_id) {
            continue;
        }
        let Some(agent_id) = agent_for(&settings, session.source) else {
            result.skipped_count += 1;
            continue;
        };
        let parsed = match tokio::task::spawn_blocking({
            let session = session.clone();
            move || parse_session(&session)
        })
        .await
        {
            Ok(Some(parsed)) if !parsed.turns.is_empty() => parsed,
            Ok(_) => {
                result.skipped_count += 1;
                continue;
            }
            Err(err) => {
                warn!(path = %session.path.display(), error = %err, "session parse task failed");
                result.skipped_count += 1;
                continue;
            }
        };
        let ParsedSession { title, turns } = parsed;
        match state
            .store
            .import_session(ImportSessionRequest {
                project_id: project.id.clone(),
                title,
                provider_agent_id: agent_id,
                model: None,
                provider_session_id: session.session_id.clone(),
                turns,
            })
            .await
        {
            Ok(_) => {
                imported_ids.insert(session.session_id);
                result.imported_count += 1;
            }
            Err(err) => {
                warn!(path = %session.path.display(), error = %err, "session import failed");
                result.skipped_count += 1;
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::path::PathBuf;

    use kingscode_agents::session_import::{DiscoveredSession, SessionSource};
    use kingscode_protocol::{AppSettings, ProviderKind};

    use super::{agent_for, group_candidates};

    fn session(source: SessionSource, id: &str, cwd: &str, modified_ms: i64) -> DiscoveredSession {
        DiscoveredSession {
            source,
            session_id: id.to_string(),
            path: PathBuf::from(format!("/tmp/{id}.jsonl")),
            cwd: cwd.to_string(),
            modified_ms: Some(modified_ms),
        }
    }

    #[test]
    fn candidates_group_by_workspace_and_count_unimported_sessions() {
        let sessions = vec![
            session(SessionSource::Claude, "a", "/work/app", 30),
            session(SessionSource::Codex, "b", "/work/app", 10),
            session(SessionSource::Claude, "c", "/work/lib", 50),
            session(SessionSource::Claude, "d", "/gone", 90),
        ];
        let imported: HashSet<String> = ["c".to_string()].into_iter().collect();
        let projects: BTreeMap<String, String> = [("/work/lib".to_string(), "p-lib".to_string())]
            .into_iter()
            .collect();
        let candidates = group_candidates(&sessions, &imported, &projects, |path| path != "/gone");
        assert_eq!(candidates.len(), 2);
        let Some(lib) = candidates.first() else {
            panic!("missing lib candidate");
        };
        assert_eq!(lib.path, "/work/lib");
        assert_eq!(lib.project_id.as_deref(), Some("p-lib"));
        assert_eq!(lib.thread_count, 0);
        assert!(lib.already_imported);
        let Some(app) = candidates.get(1) else {
            panic!("missing app candidate");
        };
        assert_eq!(app.title, "app");
        assert_eq!(app.sources, vec!["claudeAgent", "codex"]);
        assert_eq!(app.thread_count, 2);
        assert_eq!(app.last_active_at_ms, Some(30));
        assert!(!app.already_imported);
    }

    #[test]
    fn imported_sessions_run_on_a_matching_enabled_agent() {
        let mut settings = AppSettings::default();
        assert_eq!(
            agent_for(&settings, SessionSource::Claude).as_deref(),
            Some("claude-code")
        );
        // Default Codex agent runs the native `codex` CLI and matches directly.
        assert_eq!(
            agent_for(&settings, SessionSource::Codex).as_deref(),
            Some("codex-acp")
        );
        // When the built-in Codex slot still uses `codex-acp`, a separate native Codex CLI
        // agent is preferred over the ACP adapter.
        if let Some(codex_acp) = settings
            .acp_agents
            .iter_mut()
            .find(|agent| agent.id == "codex-acp")
        {
            codex_acp.command = "codex-acp".to_string();
        }
        assert_eq!(
            agent_for(&settings, SessionSource::Codex).as_deref(),
            Some("codex-acp")
        );
        let Some(mut native) = settings
            .acp_agents
            .iter()
            .find(|agent| agent.id == "claude-code")
            .cloned()
        else {
            panic!("claude-code agent missing");
        };
        native.id = "codex".to_string();
        native.command = "/opt/homebrew/bin/codex".to_string();
        native.provider = ProviderKind::Acp;
        settings.acp_agents.push(native);
        assert_eq!(
            agent_for(&settings, SessionSource::Codex).as_deref(),
            Some("codex")
        );
        for agent in &mut settings.acp_agents {
            agent.enabled = false;
        }
        assert_eq!(agent_for(&settings, SessionSource::Claude), None);
    }
}
