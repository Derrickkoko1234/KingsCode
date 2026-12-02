//! Verifies that committed `packages/protocol/src` bindings match `crates/protocol`
//! `ts-rs` output with zero drift.

use std::path::PathBuf;

use kingscode_protocol::export::{export_typescript_bindings, snapshot_ts_tree};

#[test]
fn generated_typescript_bindings_match_committed_files() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = match manifest_dir.parent().and_then(|parent| parent.parent()) {
        Some(root) => root.to_path_buf(),
        None => panic!(
            "failed to locate workspace root from {}",
            manifest_dir.display()
        ),
    };
    let committed_dir = workspace_root.join("packages").join("protocol").join("src");

    let temp_dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(err) => panic!("failed to create tempdir: {err}"),
    };
    if let Err(err) = export_typescript_bindings(temp_dir.path()) {
        panic!("failed to export fresh TypeScript bindings: {err}");
    }

    let expected = match snapshot_ts_tree(temp_dir.path()) {
        Ok(tree) => tree,
        Err(err) => panic!("failed to read generated bindings: {err}"),
    };
    // Git on Windows may check the committed bindings out with CRLF line endings.
    let actual: Vec<(PathBuf, String)> = match snapshot_ts_tree(&committed_dir) {
        Ok(tree) => tree
            .into_iter()
            .map(|(path, text)| (path, text.replace("\r\n", "\n")))
            .collect(),
        Err(err) => panic!(
            "failed to read committed bindings in {}: {err}",
            committed_dir.display()
        ),
    };

    if actual != expected {
        panic!(
            "TypeScript protocol bindings in {} are out of date; run `pnpm protocol:generate`",
            committed_dir.display()
        );
    }
}
