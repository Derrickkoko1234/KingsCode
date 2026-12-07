//! `filesystem.browse`: lists child folders on the daemon host for the add-project picker.

use std::fs;
use std::path::{Path, PathBuf};

use kingscode_protocol::{
    FilesystemBrowseEntry, FilesystemBrowseParams, FilesystemBrowseResult, RpcError,
};
use serde_json::Value;

fn expand_path(path: &str, cwd: Option<&str>) -> Result<PathBuf, String> {
    let expanded = if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let Some(home) = home else {
            return Err("Could not locate the current user's home directory".to_string());
        };
        let mut expanded = PathBuf::from(home);
        let suffix = match path.strip_prefix("~/") {
            Some(suffix) => suffix,
            None => match path.strip_prefix("~\\") {
                Some(suffix) => suffix,
                None => "",
            },
        };
        if !suffix.is_empty() {
            expanded.push(suffix);
        }
        expanded
    } else {
        PathBuf::from(path)
    };
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    let base = match cwd {
        Some(cwd) => PathBuf::from(cwd),
        None => match std::env::current_dir() {
            Ok(path) => path,
            Err(error) => {
                return Err(format!(
                    "Could not determine the current directory: {error}"
                ));
            }
        },
    };
    Ok(base.join(expanded))
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    let canonical = match fs::canonicalize(path) {
        Ok(path) => path,
        Err(error) => {
            return Err(format!(
                "Could not open folder '{}': {error}",
                path.display()
            ));
        }
    };
    let metadata = match fs::metadata(&canonical) {
        Ok(metadata) => metadata,
        Err(error) => {
            return Err(format!(
                "Could not inspect folder '{}': {error}",
                canonical.display()
            ));
        }
    };
    if !metadata.is_dir() {
        return Err(format!("'{}' is not a folder", canonical.display()));
    }
    Ok(canonical)
}

fn normalized_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn browse(partial_path: &str, cwd: Option<&str>) -> Result<FilesystemBrowseResult, String> {
    let requested = match expand_path(partial_path, cwd) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let directory = match canonical_directory(&requested) {
        Ok(path) => path,
        Err(error) => return Err(error),
    };
    let mut entries = Vec::new();
    let directory_entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) => {
            return Err(format!(
                "Could not list folder '{}': {error}",
                directory.display()
            ));
        }
    };
    for entry in directory_entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let is_directory = match entry.file_type() {
            Ok(file_type) if file_type.is_symlink() => entry.path().is_dir(),
            Ok(file_type) => file_type.is_dir(),
            Err(_) => false,
        };
        if !is_directory {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        entries.push(FilesystemBrowseEntry {
            name,
            full_path: normalized_path(&entry.path()),
        });
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    Ok(FilesystemBrowseResult {
        parent_path: normalized_path(&directory),
        entries,
    })
}

fn rpc_error(code: &str, message: impl Into<String>) -> RpcError {
    RpcError {
        code: code.to_string(),
        message: message.into(),
    }
}

/// Parses and runs `filesystem.browse`, keeping blocking host IO off the async runtime.
pub(crate) async fn dispatch(params: Value) -> Result<Value, RpcError> {
    let parsed: FilesystemBrowseParams = match serde_json::from_value(params) {
        Ok(parsed) => parsed,
        Err(error) => {
            return Err(rpc_error(
                "invalid_params",
                format!("Invalid RPC params: {error}"),
            ));
        }
    };
    let result =
        tokio::task::spawn_blocking(move || browse(&parsed.partial_path, parsed.cwd.as_deref()))
            .await;
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            return Err(rpc_error(
                "internal_error",
                format!("filesystem browse task failed: {error}"),
            ));
        }
    };
    match result {
        Ok(result) => match serde_json::to_value(result) {
            Ok(value) => Ok(value),
            Err(error) => Err(rpc_error(
                "internal_error",
                format!("Failed to serialize RPC result: {error}"),
            )),
        },
        Err(error) => Err(rpc_error("internal_error", error)),
    }
}

#[cfg(test)]
mod tests {
    use super::{browse, dispatch};
    use serde_json::json;
    use std::fmt::Debug;
    use std::fs;
    use std::path::Path;

    fn ok_or_panic<T, E: Debug>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }

    fn canonical_path(path: &Path) -> String {
        ok_or_panic(fs::canonicalize(path), "canonicalize test path")
            .to_string_lossy()
            .into_owned()
    }

    fn entry_names(result: &kingscode_protocol::FilesystemBrowseResult) -> Vec<&str> {
        result
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect()
    }

    #[test]
    fn lists_only_directories_sorted_case_insensitively() {
        let root = ok_or_panic(tempfile::tempdir(), "create browse root");
        for name in ["beta", "Alpha", "Zebra"] {
            ok_or_panic(
                fs::create_dir(root.path().join(name)),
                "create child folder",
            );
        }
        ok_or_panic(
            fs::write(root.path().join("ignore.txt"), "not a folder"),
            "create child file",
        );

        let result = ok_or_panic(browse(&canonical_path(root.path()), None), "browse root");
        assert_eq!(result.parent_path, canonical_path(root.path()));
        assert_eq!(entry_names(&result), vec!["Alpha", "beta", "Zebra"]);
        assert!(
            result
                .entries
                .iter()
                .all(|entry| Path::new(&entry.full_path).is_dir())
        );
    }

    #[cfg(unix)]
    #[test]
    fn includes_symlinks_to_directories_and_skips_broken_symlinks() {
        use std::os::unix::fs::symlink;

        let root = ok_or_panic(tempfile::tempdir(), "create symlink browse root");
        let target = ok_or_panic(tempfile::tempdir(), "create symlink target");
        ok_or_panic(
            symlink(target.path(), root.path().join("linked")),
            "link directory",
        );
        ok_or_panic(
            symlink(root.path().join("missing"), root.path().join("broken")),
            "link missing path",
        );

        let result = ok_or_panic(
            browse(&canonical_path(root.path()), None),
            "browse symlinks",
        );
        assert_eq!(entry_names(&result), vec!["linked"]);
    }

    #[test]
    fn expands_home_prefixes() {
        let home = match std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            Some(home) => home,
            None => panic!("test requires a home directory"),
        };
        let root = ok_or_panic(
            tempfile::tempdir_in(Path::new(&home)),
            "create home child folder",
        );
        let name = root
            .path()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(name) = name else {
            panic!("temporary directory has no name");
        };
        let expected_parent = canonical_path(root.path());

        for partial_path in [format!("~/{name}"), format!("~\\{name}")] {
            let result = ok_or_panic(browse(&partial_path, None), "browse home path");
            assert_eq!(result.parent_path, expected_parent);
        }
    }

    #[test]
    fn resolves_relative_paths_against_cwd() {
        let root = ok_or_panic(tempfile::tempdir(), "create relative browse root");
        let project = root.path().join("project");
        ok_or_panic(fs::create_dir(&project), "create project folder");
        ok_or_panic(fs::create_dir(project.join("src")), "create source folder");

        let result = ok_or_panic(
            // No `./` prefix: on Windows the canonical cwd is a `\\?\` verbatim path, where `.`
            // components are not normalized.
            browse("project", Some(&canonical_path(root.path()))),
            "browse relative path",
        );
        assert_eq!(result.parent_path, canonical_path(&project));
        assert_eq!(entry_names(&result), vec!["src"]);
    }

    #[test]
    fn rejects_file_paths() {
        let root = ok_or_panic(tempfile::tempdir(), "create file browse root");
        let file = root.path().join("file.txt");
        ok_or_panic(fs::write(&file, "not a folder"), "create file");

        match browse(&canonical_path(&file), None) {
            Ok(_) => panic!("expected browsing a file to fail"),
            Err(error) => assert!(
                error.contains("is not a folder"),
                "unexpected error: {error}"
            ),
        }
    }

    #[test]
    fn rejects_missing_paths() {
        let root = ok_or_panic(tempfile::tempdir(), "create missing browse root");
        let missing = root.path().join("missing");

        match browse(missing.to_string_lossy().as_ref(), None) {
            Ok(_) => panic!("expected browsing a missing path to fail"),
            Err(error) => assert!(
                error.contains("Could not open folder"),
                "unexpected error: {error}"
            ),
        }
    }

    #[tokio::test]
    async fn dispatch_rejects_invalid_params() {
        match dispatch(json!({})).await {
            Ok(_) => panic!("expected missing partialPath to fail"),
            Err(error) => assert_eq!(error.code, "invalid_params"),
        }
    }
}
