use kingscode_core::db::DB_FILENAME;
use kingscode_core::{CoreDb, CoreStore};
use kingscode_protocol::ProjectAddParams;
use tempfile::TempDir;

fn ok<T, E: std::fmt::Display>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(v) => v,
        Err(err) => panic!("{ctx}: {err}"),
    }
}

#[tokio::test]
async fn snapshot_copies_live_database_without_touching_source() {
    let dir = ok(TempDir::new(), "tempdir");
    let src_dir = dir.path().join("release");
    let dest_dir = dir.path().join("dev");
    ok(std::fs::create_dir_all(&dest_dir), "mkdir dev");

    // Keep the source open (WAL mode, uncheckpointed writes) to mimic a running instance.
    let src_store = CoreStore::new(ok(CoreDb::open(&src_dir).await, "open source"));
    let project_root = dir.path().join("repo");
    ok(std::fs::create_dir_all(&project_root), "mkdir repo");
    ok(
        src_store
            .add_project(ProjectAddParams {
                id: None,
                name: Some("Repo".to_string()),
                root_path: project_root.to_string_lossy().to_string(),
                setup_script: None,
            })
            .await,
        "add project",
    );

    ok(
        CoreDb::snapshot_into(&src_dir.join(DB_FILENAME), &dest_dir.join(DB_FILENAME)).await,
        "snapshot",
    );

    let dest_store = CoreStore::new(ok(CoreDb::open(&dest_dir).await, "open snapshot"));
    let projects = ok(dest_store.list_projects().await, "list projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects.first().map(|p| p.name.as_str()), Some("Repo"));

    // Source stays usable and unchanged.
    let src_projects = ok(src_store.list_projects().await, "list source projects");
    assert_eq!(src_projects.len(), 1);
    assert!(!dest_dir.join("kingscode.db.snapshot-tmp").exists());
}
