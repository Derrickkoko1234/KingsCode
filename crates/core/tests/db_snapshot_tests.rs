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
        sqlx::query("INSERT INTO environment_meta (id, environment_id, label, machine_kind, exposure_mode, created_at_ms, updated_at_ms) VALUES (1, 'release-id', 'release', 'desktop', 'lan', 0, 0)")
            .execute(src_store.db().writer()).await,
        "seed release identity",
    );
    ok(
        CoreDb::seed_development_database(&src_dir.join(DB_FILENAME), &dest_dir).await,
        "snapshot",
    );

    let dest_store = CoreStore::new(ok(CoreDb::open(&dest_dir).await, "open snapshot"));
    let projects = ok(dest_store.list_projects().await, "list projects");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects.first().map(|p| p.name.as_str()), Some("Repo"));

    for (store, expected) in [(&src_store, 1_i64), (&dest_store, 0)] {
        assert_eq!(
            ok(
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM environment_meta")
                    .fetch_one(store.db().reader())
                    .await,
                "count identities"
            ),
            expected
        );
    }

    // Source stays usable and unchanged.
    let src_projects = ok(src_store.list_projects().await, "list source projects");
    assert_eq!(src_projects.len(), 1);
    assert!(!dest_dir.join("kingscode.db.snapshot-tmp").exists());
}
