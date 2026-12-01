//! Paged reads of a thread's recent messages.

use std::fmt::Debug;

use kingscode_core::{CoreDb, CoreStore};
use kingscode_protocol::{DurableEvent, ProjectAddParams, ThreadCreateParams};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

#[tokio::test]
async fn recent_messages_page_backwards_in_order_and_skip_other_events() {
    let data_dir = ok_or_panic(tempfile::tempdir(), "tempdir");
    let proj_dir = ok_or_panic(tempfile::tempdir(), "proj tempdir");
    let store = CoreStore::new(ok_or_panic(CoreDb::open(data_dir.path()).await, "open"));
    let project = ok_or_panic(
        store
            .add_project(ProjectAddParams {
                id: None,
                root_path: proj_dir.path().to_string_lossy().into_owned(),
                name: Some("Repo".to_string()),
                setup_script: None,
            })
            .await,
        "add_project",
    );
    let thread = ok_or_panic(
        store
            .create_thread(
                ThreadCreateParams {
                    id: None,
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
    let turn = ok_or_panic(store.create_turn(&thread.id).await, "create_turn");
    for index in 0..5 {
        let event = if index % 2 == 0 {
            DurableEvent::UserMessage {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                message_id: format!("m{index}"),
                text: format!("question {index}"),
                attachments: Vec::new(),
                context_json: None,
            }
        } else {
            DurableEvent::MessageCompleted {
                thread_id: thread.id.clone(),
                turn_id: turn.id.clone(),
                message_id: format!("m{index}"),
                content_index: 0,
                text: format!("answer {index}"),
            }
        };
        ok_or_panic(
            store
                .append_durable_event(&thread.id, Some(&turn.id), event)
                .await,
            "append",
        );
        // Not a message: must never show up.
        ok_or_panic(
            store
                .append_durable_event(
                    &thread.id,
                    Some(&turn.id),
                    DurableEvent::ModeChanged {
                        thread_id: thread.id.clone(),
                        mode_id: "code".to_string(),
                    },
                )
                .await,
            "append mode",
        );
    }

    let newest = ok_or_panic(
        store.recent_thread_messages(&thread.id, None, 2).await,
        "newest page",
    );
    let texts: Vec<&str> = newest.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["answer 3", "question 4"]);
    assert_eq!(newest.first().map(|m| m.role), Some("assistant"));
    assert_eq!(newest.last().map(|m| m.role), Some("user"));

    let Some(oldest_seq) = newest.first().map(|m| m.seq) else {
        panic!("expected a page");
    };
    let older = ok_or_panic(
        store
            .recent_thread_messages(&thread.id, Some(oldest_seq), 10)
            .await,
        "older page",
    );
    let texts: Vec<&str> = older.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["question 0", "answer 1", "question 2"]);
}
