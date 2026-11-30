//! A project's folders on disk: repositories directly inside it, folders a `.code-workspace`
//! file lists, and the favicon file it most likely uses.

use std::path::{Path, PathBuf};

use kingscode_protocol::{WorkspaceScanFoldersResult, WorkspaceScannedFolderInfo};
use serde_json::Value;

/// Folders a scan never offers.
const SKIPPED_FOLDERS: &[&str] = &["node_modules", "target", "dist", "build", "vendor", ".git"];
/// Scans stop here so a huge folder cannot stall the request.
const MAX_SCANNED_FOLDERS: usize = 512;

/// Where projects usually keep their icon, in the order they are tried (T3 Code's list).
const FAVICON_CANDIDATES: &[&str] = &[
    "favicon.svg",
    "favicon.ico",
    "favicon.png",
    "public/favicon.svg",
    "public/favicon.ico",
    "public/favicon.png",
    "static/favicon.svg",
    "static/favicon.ico",
    "static/favicon.png",
    "app/favicon.ico",
    "app/icon.svg",
    "app/icon.png",
    "src/app/favicon.ico",
    "src/app/icon.svg",
    "src/app/icon.png",
    "assets/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    "logo.svg",
    "logo.png",
    "icon.svg",
    "icon.png",
    ".github/logo.svg",
    ".github/logo.png",
    "docs/logo.svg",
    "docs/logo.png",
    "apps/web/public/favicon.svg",
    "apps/web/public/favicon.ico",
    "apps/web/public/favicon.png",
];

pub struct ChildFolder {
    pub path: String,
    pub name: String,
    pub is_git_repository: bool,
}

fn is_git_repository(path: &Path) -> bool {
    path.join(".git").exists()
}

/// `git`, `plain` or `missing`.
pub fn folder_state(path: &Path) -> &'static str {
    if !path.is_dir() {
        "missing"
    } else if is_git_repository(path) {
        "git"
    } else {
        "plain"
    }
}

/// The visible folders one level under `root`, sorted by name.
pub fn child_folders(root: &Path) -> Vec<ChildFolder> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut folders: Vec<ChildFolder> = entries
        .flatten()
        .take(MAX_SCANNED_FOLDERS)
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || SKIPPED_FOLDERS.contains(&name.as_str()) || !path.is_dir() {
                return None;
            }
            Some(ChildFolder {
                is_git_repository: is_git_repository(&path),
                path: path.display().to_string(),
                name,
            })
        })
        .collect();
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    folders
}

/// The first `*.code-workspace` file directly in `root`.
fn code_workspace_file(root: &Path) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return None;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "code-workspace")
        })
        .collect();
    files.sort();
    files.into_iter().next()
}

/// Folder paths a `.code-workspace` file lists, resolved against its folder. The file is JSON
/// with comments, which are stripped line by line.
pub fn code_workspace_folders(file: &Path) -> Vec<PathBuf> {
    let Ok(raw) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let cleaned: String = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let Ok(value) = serde_json::from_str::<Value>(&cleaned) else {
        return Vec::new();
    };
    let Some(base) = file.parent() else {
        return Vec::new();
    };
    let Some(folders) = value.get("folders").and_then(Value::as_array) else {
        return Vec::new();
    };
    folders
        .iter()
        .filter_map(|folder| folder.get("path").and_then(Value::as_str))
        .map(|path| {
            let candidate = Path::new(path);
            let joined = if candidate.is_absolute() {
                candidate.to_path_buf()
            } else {
                base.join(candidate)
            };
            match dunce_canonical(&joined) {
                Some(resolved) => resolved,
                None => joined,
            }
        })
        .collect()
}

fn dunce_canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

pub fn scan(root: &Path) -> WorkspaceScanFoldersResult {
    let workspace_file = code_workspace_file(root);
    let canonical_root = match dunce_canonical(root) {
        Some(path) => path,
        None => root.to_path_buf(),
    };
    let folders = match workspace_file.as_ref() {
        Some(file) => code_workspace_folders(file)
            .into_iter()
            .filter(|path| path != root && *path != canonical_root)
            .map(|path| WorkspaceScannedFolderInfo {
                name: match path.file_name() {
                    Some(name) => name.to_string_lossy().into_owned(),
                    None => path.display().to_string(),
                },
                is_git_repository: is_git_repository(&path),
                path: path.display().to_string(),
                source: "code-workspace".to_string(),
            })
            .collect(),
        None => child_folders(root)
            .into_iter()
            .map(|child| WorkspaceScannedFolderInfo {
                path: child.path,
                name: child.name,
                is_git_repository: child.is_git_repository,
                source: "child".to_string(),
            })
            .collect(),
    };
    WorkspaceScanFoldersResult {
        workspace_root: root.display().to_string(),
        is_git_repository: is_git_repository(root),
        code_workspace_file: workspace_file.map(|file| file.display().to_string()),
        folders,
    }
}

/// The relative path of the first favicon candidate that exists in `root`.
pub fn find_favicon(root: &Path) -> Option<String> {
    FAVICON_CANDIDATES
        .iter()
        .find(|candidate| root.join(candidate).is_file())
        .map(|candidate| (*candidate).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_children_workspace_files_and_favicons() {
        let Ok(dir) = tempfile::tempdir() else {
            return;
        };
        let root = dir.path();
        let _ = std::fs::create_dir_all(root.join("api/.git"));
        let _ = std::fs::create_dir_all(root.join("docs"));
        let _ = std::fs::create_dir_all(root.join("node_modules/x"));
        let _ = std::fs::create_dir_all(root.join("public"));
        let _ = std::fs::write(root.join("public/favicon.png"), b"png");

        let children = child_folders(root);
        let names: Vec<&str> = children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["api", "docs", "public"]);
        assert!(
            children
                .iter()
                .any(|c| c.name == "api" && c.is_git_repository)
        );
        assert_eq!(find_favicon(root).as_deref(), Some("public/favicon.png"));
        assert_eq!(folder_state(&root.join("api")), "git");
        assert_eq!(folder_state(&root.join("nope")), "missing");

        let _ = std::fs::write(
            root.join("team.code-workspace"),
            "{\n // comment\n \"folders\": [{\"path\": \"api\"}, {\"path\": \".\"}]\n}",
        );
        let result = scan(root);
        assert_eq!(result.folders.len(), 1);
        assert!(result.folders.iter().all(|f| f.source == "code-workspace"));
        assert!(result.code_workspace_file.is_some());
    }
}
