//! Generates `packages/protocol/src` TypeScript bindings from `crates/protocol`.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let Some(workspace_root) = manifest_dir.parent().and_then(|parent| parent.parent()) else {
        eprintln!(
            "Failed to resolve workspace root from {}",
            manifest_dir.display()
        );
        std::process::exit(1);
    };
    let target_dir = workspace_root.join("packages").join("protocol").join("src");
    if let Err(err) = kingscode_protocol::export::export_typescript_bindings(&target_dir) {
        eprintln!("Failed to export TypeScript bindings: {err}");
        std::process::exit(1);
    }
    println!(
        "Exported TypeScript protocol bindings to {}",
        target_dir.display()
    );
}
