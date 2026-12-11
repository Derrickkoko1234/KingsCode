//! Per-thread folders for "No project" threads. Every thread started in the
//! scratch project works in its own new folder, `<scratch>/<date>-<first words>-<id>`, so
//! unrelated chats never share files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kingscode_protocol::{RpcError, ThreadCreateParams, WorkspaceMode};
use uuid::Uuid;

use crate::DaemonState;

/// Where the scratch project and its thread folders live under the data directory.
pub(crate) fn scratch_root(data_dir: &Path) -> PathBuf {
    data_dir.join("scratch")
}

/// Up to five lowercase ASCII words of `text`, joined by dashes and capped at 48 characters.
fn folder_words(text: &str) -> String {
    let words: Vec<String> = text
        .to_lowercase()
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(5)
        .map(str::to_string)
        .collect();
    let joined = words.join("-");
    let capped: String = joined.chars().take(48).collect();
    capped.trim_end_matches('-').to_string()
}

/// Folder names to try, in order: the id's last 8 characters, the full id, then the full id
/// with a random suffix.
fn candidate_folder_names(date: &str, text: &str, thread_id: &str) -> Vec<String> {
    let id: String = thread_id
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    let short_id: String = id
        .chars()
        .skip(id.chars().count().saturating_sub(8))
        .collect();
    let words = folder_words(text);
    let name = |id_part: &str| {
        [date, words.as_str(), id_part]
            .iter()
            .filter(|part| !part.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("-")
    };
    let random = Uuid::new_v4().simple().to_string();
    let random_suffix: String = random.chars().take(8).collect();
    vec![
        name(&short_id),
        name(&id),
        format!("{}-{random_suffix}", name(&id)),
    ]
}

fn internal_error(message: String) -> RpcError {
    RpcError {
        code: "internal_error".to_string(),
        message,
    }
}

/// For a thread created in the scratch project without a folder of its own, creates a fresh
/// folder named from its first message (or title) and points the thread at it. Other threads
/// are left unchanged.
pub(crate) async fn prepare_scratch_folder_for_thread(
    state: &Arc<DaemonState>,
    params: &mut ThreadCreateParams,
) -> Result<(), RpcError> {
    let has_folder = params
        .worktree_path
        .as_deref()
        .is_some_and(|path| !path.trim().is_empty());
    if params.workspace_mode == Some(WorkspaceMode::Worktree) || has_folder {
        return Ok(());
    }
    let project = match state.store.get_project(&params.project_id).await {
        Ok(project) => project,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    let root = scratch_root(state.store.data_dir());
    // The scratch project stores its canonical root; a missing root means no scratch project.
    let Ok(canonical_root) = std::fs::canonicalize(&root) else {
        return Ok(());
    };
    if Path::new(&project.root_path) != canonical_root {
        return Ok(());
    }

    create_thread_folder(&canonical_root, params).await
}

/// A delegated scratch thread keeps its parent's project and permission ceiling, but starts
/// in its own empty directory. Never accept a caller-supplied path for this.
pub(crate) async fn prepare_delegated_folder(
    state: &Arc<DaemonState>,
    params: &mut ThreadCreateParams,
) -> Result<(), RpcError> {
    let root = scratch_root(state.store.data_dir());
    let scratch = match state.store.ensure_scratch_project(&root).await {
        Ok(project) => project,
        Err(err) => return Err(crate::ws::map_core_error(err)),
    };
    create_thread_folder(Path::new(&scratch.root_path), params).await
}

async fn create_thread_folder(
    canonical_root: &Path,
    params: &mut ThreadCreateParams,
) -> Result<(), RpcError> {
    let thread_id = match params
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(existing) => existing.to_string(),
        None => Uuid::new_v4().to_string(),
    };
    params.id = Some(thread_id.clone());
    let text = match (params.initial_message.as_deref(), params.title.as_deref()) {
        (Some(message), _) if !message.trim().is_empty() => message.to_string(),
        (_, Some(title)) => title.to_string(),
        _ => String::new(),
    };
    let date = jiff::Timestamp::now().strftime("%Y-%m-%d").to_string();

    for name in candidate_folder_names(&date, &text, &thread_id) {
        let folder = canonical_root.join(&name);
        // `create_dir` (not `create_dir_all`) fails if the folder exists, so two threads can
        // never claim one folder.
        match tokio::fs::create_dir(&folder).await {
            Ok(()) => {
                params.worktree_path = Some(folder.to_string_lossy().into_owned());
                return Ok(());
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(internal_error(format!(
                    "Could not create the folder {}: {err}",
                    folder.display()
                )));
            }
        }
    }
    Err(internal_error(
        "Could not find a free folder name for this thread.".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::{candidate_folder_names, folder_words};

    #[test]
    fn names_follow_the_date_first_words_and_thread_id() {
        assert_eq!(
            folder_words("I have both T3Code and KingsCode installed, which is faster?"),
            "i-have-both-t3code-and"
        );
        assert_eq!(folder_words("¿¿"), "");
        let names = candidate_folder_names(
            "2026-11-29",
            "Check my Documents folder",
            "96E7864A-0000-4000-8000-0123456789ab",
        );
        assert_eq!(
            names.first().map(String::as_str),
            Some("2026-11-29-check-my-documents-folder-456789ab")
        );
        assert_eq!(
            names.get(1).map(String::as_str),
            Some("2026-11-29-check-my-documents-folder-96e7864a0000400080000123456789ab")
        );
        assert_eq!(
            candidate_folder_names("2026-11-29", "", "abc")
                .first()
                .map(String::as_str),
            Some("2026-11-29-abc")
        );
    }
}
