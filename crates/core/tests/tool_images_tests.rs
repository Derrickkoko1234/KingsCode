//! Tool output images are stored as thread blobs referenced from tool events: they replay with
//! the thread, are copied by fork, survive GC and go away with their thread.

use std::fmt::Debug;

use kingscode_core::{CoreDb, CoreStore, ForkThreadRequest};
use kingscode_protocol::{
    DurableEvent, ProjectAddParams, ThreadCreateParams, ToolOutputImageRef, TurnStatus,
};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nscreenshot";

fn image_blob_ids(events: &[kingscode_protocol::ThreadEventRecord]) -> Vec<String> {
    events
        .iter()
        .flat_map(|record| match &record.event {
            DurableEvent::ToolCallUpdated { images, .. }
            | DurableEvent::ToolCallFinished { images, .. } => images.clone(),
            _ => Vec::new(),
        })
        .map(|image| image.blob_id)
        .collect()
}

#[tokio::test]
async fn tool_output_images_replay_fork_survive_gc_and_die_with_their_thread() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let db = ok_or_panic(CoreDb::open(data_dir.path()).await, "CoreDb::open");
    let store = CoreStore::new(db.clone());
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: None,
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let source = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: Some("img-source".to_string()),
                    project_id: project.id.clone(),
                    title: None,
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "opencode",
            )
            .await,
        "create_thread",
    );
    let turn = ok_or_panic(store.create_turn(&source.id).await, "create_turn");

    // The image is written first, then the event that references it commits.
    let blob = ok_or_panic(
        store
            .store_blob(
                Some(&source.id),
                "tool_output_image",
                "image/png",
                PNG_BYTES,
            )
            .await,
        "store image blob",
    );
    let image = ToolOutputImageRef {
        blob_id: blob.id.clone(),
        mime_type: "image/png".to_string(),
        byte_size: PNG_BYTES.len() as u64,
    };
    for event in [
        DurableEvent::ToolCallStarted {
            thread_id: source.id.clone(),
            turn_id: turn.id.clone(),
            call_id: "shot-1".to_string(),
            title: "mcp__playwright__browser_take_screenshot".to_string(),
            tool_kind: "other".to_string(),
            raw_input: serde_json::json!({}),
            parent_call_id: None,
        },
        DurableEvent::ToolCallFinished {
            thread_id: source.id.clone(),
            turn_id: turn.id.clone(),
            call_id: "shot-1".to_string(),
            status: "completed".to_string(),
            output: Some("Took a screenshot".to_string()),
            raw_output: None,
            images: vec![image.clone()],
        },
    ] {
        ok_or_panic(
            store
                .append_durable_event(&source.id, Some(&turn.id), event)
                .await,
            "append",
        );
    }
    ok_or_panic(
        store
            .finish_turn(&turn.id, TurnStatus::Completed, None, None, None)
            .await,
        "finish_turn",
    );

    // Replay (an app restart or WebView reload) returns the reference, and the blob reads back.
    let replay = ok_or_panic(store.subscribe_thread(&source.id, 0).await, "replay");
    assert_eq!(
        image_blob_ids(&replay.initial.events),
        vec![blob.id.clone()]
    );
    let (record, bytes) = ok_or_panic(store.read_blob_bytes(&blob.id).await, "read blob");
    assert_eq!(record.mime_type, "image/png");
    assert_eq!(bytes, PNG_BYTES);
    let output = ok_or_panic(
        store.read_tool_output(&source.id, "shot-1").await,
        "read_tool_output",
    );
    assert_eq!(output.images, vec![image.clone()]);

    // Orphan GC keeps blobs bound to a thread.
    ok_or_panic(
        store
            .gc_orphaned_blobs(
                i64::MAX,
                kingscode_core::DEFAULT_UNBOUND_BLOB_MAX_AGE_MS,
                true,
            )
            .await,
        "gc",
    );
    assert!(store.get_blob(&blob.id).await.is_ok());

    // A fork gets its own copy of the image.
    let forked = ok_or_panic(
        store
            .fork_thread(ForkThreadRequest {
                source_thread_id: source.id.clone(),
                target_thread_id: Some("img-fork".to_string()),
                up_to_turn_id: Some(turn.id.clone()),
                up_to_turn_index: None,
                title: None,
                side_chat: false,
            })
            .await,
        "fork_thread",
    );
    let fork_replay = ok_or_panic(
        store.subscribe_thread(&forked.thread.id, 0).await,
        "replay fork",
    );
    let fork_blob_ids = image_blob_ids(&fork_replay.initial.events);
    assert_eq!(fork_blob_ids.len(), 1);
    let Some(fork_blob_id) = fork_blob_ids.first().cloned() else {
        panic!("expected a copied image");
    };
    assert_ne!(fork_blob_id, blob.id);
    let fork_record = ok_or_panic(store.get_blob(&fork_blob_id).await, "fork blob record");
    assert_eq!(fork_record.thread_id.as_deref(), Some("img-fork"));
    assert_eq!(fork_record.mime_type, "image/png");

    // Deleting the source removes its blob and leaves the fork's.
    let source_path = ok_or_panic(store.blob_abs_path(&record), "source path");
    assert!(ok_or_panic(
        store.delete_thread(&source.id).await,
        "delete source"
    ));
    assert!(store.get_blob(&blob.id).await.is_err());
    assert!(!source_path.exists());
    let (_, fork_bytes) = ok_or_panic(store.read_blob_bytes(&fork_blob_id).await, "fork bytes");
    assert_eq!(fork_bytes, PNG_BYTES);

    // Deleting the fork removes the last copy.
    let fork_path = ok_or_panic(store.blob_abs_path(&fork_record), "fork path");
    assert!(ok_or_panic(
        store.delete_thread(&forked.thread.id).await,
        "delete fork"
    ));
    assert!(store.get_blob(&fork_blob_id).await.is_err());
    assert!(!fork_path.exists());

    db.close().await;
}

#[test]
fn tool_events_stored_before_images_existed_still_deserialize() {
    let finished = r#"{"kind":"tool_call_finished","thread_id":"t","turn_id":"u","call_id":"c","status":"completed","output":"ok","raw_output":null}"#;
    match ok_or_panic(serde_json::from_str::<DurableEvent>(finished), "finished") {
        DurableEvent::ToolCallFinished { images, .. } => assert!(images.is_empty()),
        other => panic!("unexpected event: {other:?}"),
    }
    let updated = r#"{"kind":"tool_call_updated","thread_id":"t","turn_id":"u","call_id":"c","status":"in_progress","title":null,"output":null,"raw_output":null}"#;
    match ok_or_panic(serde_json::from_str::<DurableEvent>(updated), "updated") {
        DurableEvent::ToolCallUpdated { images, .. } => assert!(images.is_empty()),
        other => panic!("unexpected event: {other:?}"),
    }
}
