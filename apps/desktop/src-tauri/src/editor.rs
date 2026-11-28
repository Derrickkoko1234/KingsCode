//! External editor launcher locked to a closed enum, argv-only process spawning,
//! and canonicalized workspace-root boundary verification.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Supported desktop editors and file managers that KingsCode can launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalEditor {
    VsCode,
    Cursor,
    Zed,
    Sublime,
    Finder,
}

/// Validates that `target` resolves inside one of `registered_roots`, rejecting
/// `..` traversal, symlink escapes, and paths outside registered workspaces.
pub fn validate_workspace_path(
    target: &Path,
    registered_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    if registered_roots.is_empty() {
        return Err("No registered workspaces available for external open".to_string());
    }

    let canonical_target = match fs::canonicalize(target) {
        Ok(path) => path,
        Err(err) => {
            return Err(format!(
                "Cannot resolve target path '{}': {err}",
                target.display()
            ));
        }
    };

    for root in registered_roots {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        if canonical_target.starts_with(&canonical_root) {
            return Ok(canonical_target);
        }
    }

    Err(format!(
        "Path '{}' is outside registered workspaces",
        canonical_target.display()
    ))
}

/// Opens a validated workspace path inside the chosen external editor or file manager
/// without invoking a shell.
pub fn open_in_editor(
    editor: ExternalEditor,
    target: &Path,
    registered_roots: &[PathBuf],
) -> Result<(), String> {
    let canonical_target = match validate_workspace_path(target, registered_roots) {
        Ok(path) => path,
        Err(err) => return Err(err),
    };
    let target_arg = canonical_target.to_string_lossy().into_owned();

    let mut command = build_editor_command(editor, &target_arg, &canonical_target);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    match command.spawn() {
        Ok(_child) => Ok(()),
        Err(err) => Err(format!("Failed to launch external editor: {err}")),
    }
}

#[cfg(target_os = "macos")]
fn build_editor_command(
    editor: ExternalEditor,
    target_arg: &str,
    canonical_target: &Path,
) -> Command {
    let mut cmd = Command::new("open");
    match editor {
        ExternalEditor::VsCode => {
            cmd.args(["-a", "Visual Studio Code", target_arg]);
        }
        ExternalEditor::Cursor => {
            cmd.args(["-a", "Cursor", target_arg]);
        }
        ExternalEditor::Zed => {
            cmd.args(["-a", "Zed", target_arg]);
        }
        ExternalEditor::Sublime => {
            cmd.args(["-a", "Sublime Text", target_arg]);
        }
        ExternalEditor::Finder => {
            if canonical_target.is_dir() {
                cmd.arg(target_arg);
            } else {
                cmd.args(["-R", target_arg]);
            }
        }
    }
    cmd
}

#[cfg(not(target_os = "macos"))]
fn build_editor_command(
    editor: ExternalEditor,
    target_arg: &str,
    _canonical_target: &Path,
) -> Command {
    match editor {
        ExternalEditor::VsCode => {
            let mut cmd = Command::new("code");
            cmd.arg(target_arg);
            cmd
        }
        ExternalEditor::Cursor => {
            let mut cmd = Command::new("cursor");
            cmd.arg(target_arg);
            cmd
        }
        ExternalEditor::Zed => {
            let mut cmd = Command::new("zed");
            cmd.arg(target_arg);
            cmd
        }
        ExternalEditor::Sublime => {
            let mut cmd = Command::new("subl");
            cmd.arg(target_arg);
            cmd
        }
        ExternalEditor::Finder => {
            #[cfg(target_os = "windows")]
            let mut cmd = Command::new("explorer");
            #[cfg(not(target_os = "windows"))]
            let mut cmd = Command::new("xdg-open");
            cmd.arg(target_arg);
            cmd
        }
    }
}

#[cfg(test)]
mod tests {
    use super::validate_workspace_path;
    use std::fs;
    use std::path::PathBuf;

    fn ok_or_panic<T, E: std::fmt::Debug>(res: Result<T, E>, ctx: &str) -> T {
        match res {
            Ok(val) => val,
            Err(err) => panic!("{ctx}: {err:?}"),
        }
    }

    #[test]
    fn accepts_valid_path_inside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let file_path = root_dir.path().join("src").join("main.rs");
        let Some(parent) = file_path.parent() else {
            panic!("expected parent");
        };
        ok_or_panic(fs::create_dir_all(parent), "create src dir");
        ok_or_panic(fs::write(&file_path, "fn main() {}"), "write file");

        let roots = vec![root_dir.path().to_path_buf()];
        let validated = ok_or_panic(
            validate_workspace_path(&file_path, &roots),
            "valid file in workspace",
        );
        let canon_root = ok_or_panic(fs::canonicalize(root_dir.path()), "canon root");
        assert!(validated.starts_with(&canon_root));
    }

    #[test]
    fn rejects_parent_traversal_outside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let secret = outside_dir.path().join("secret.txt");
        ok_or_panic(fs::write(&secret, "secret"), "write outside secret");

        let mut traversal = PathBuf::from(root_dir.path());
        traversal.push("..");
        if let Some(name) = outside_dir.path().file_name() {
            traversal.push(name);
            traversal.push("secret.txt");
        }

        let roots = vec![root_dir.path().to_path_buf()];
        assert!(validate_workspace_path(&traversal, &roots).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_outside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let secret = outside_dir.path().join("secret.txt");
        ok_or_panic(fs::write(&secret, "secret"), "write secret");

        let link_path = root_dir.path().join("escape_link");
        ok_or_panic(
            std::os::unix::fs::symlink(&secret, &link_path),
            "create symlink",
        );

        let roots = vec![root_dir.path().to_path_buf()];
        assert!(validate_workspace_path(&link_path, &roots).is_err());
    }

    #[test]
    fn rejects_unregistered_workspace_paths() {
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let file = outside_dir.path().join("foo.txt");
        ok_or_panic(fs::write(&file, "x"), "write foo");

        assert!(validate_workspace_path(&file, &[]).is_err());

        let registered = ok_or_panic(tempfile::tempdir(), "registered tempdir");
        assert!(validate_workspace_path(&file, &[registered.path().to_path_buf()]).is_err());
    }
}
