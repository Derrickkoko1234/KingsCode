//! Integration tests for `kingscode-git`: root confinement (blocking `..` and symlink
//! escapes), search, managed locked worktrees + checkpoint ref cleanup, diffs, and watcher.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use kingscode_git::{
    GitError, GitRunner, SetupScriptRunner, WorkspaceWatcher, diff, workspace_fs, worktree,
};

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

fn run_git_sync(cwd: &Path, args: &[&str]) {
    let output = ok_or_panic(
        Command::new("git").arg("-C").arg(cwd).args(args).output(),
        "run git",
    );
    if !output.status.success() {
        panic!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn init_test_repo() -> tempfile::TempDir {
    let dir = ok_or_panic(tempfile::tempdir(), "repo tempdir");
    run_git_sync(dir.path(), &["init", "-b", "main"]);
    run_git_sync(
        dir.path(),
        &["config", "user.email", "test@kingscode.local"],
    );
    run_git_sync(dir.path(), &["config", "user.name", "KingsCode Test"]);
    ok_or_panic(
        fs::write(dir.path().join("README.md"), "# Hello\nline2\n"),
        "write README",
    );
    ok_or_panic(fs::create_dir_all(dir.path().join("src")), "mkdir src");
    ok_or_panic(
        fs::write(dir.path().join("src/app.ts"), "export const answer = 42;\n"),
        "write app.ts",
    );
    ok_or_panic(
        fs::write(dir.path().join(".gitignore"), "ignored.log\n"),
        "write gitignore",
    );
    ok_or_panic(
        fs::write(dir.path().join("ignored.log"), "secret log line\n"),
        "write ignored",
    );
    run_git_sync(dir.path(), &["add", "."]);
    run_git_sync(dir.path(), &["commit", "-m", "initial commit"]);
    ok_or_panic(
        fs::write(dir.path().join("ignored.log"), "secret log line\n"),
        "re-write untracked ignored",
    );
    dir
}

#[test]
fn workspace_fs_blocks_traversal_and_symlink_escapes_and_searches_respecting_gitignore() {
    let repo = init_test_repo();
    let outside = ok_or_panic(tempfile::tempdir(), "outside dir");
    let secret_file = outside.path().join("secret.txt");
    ok_or_panic(fs::write(&secret_file, "top secret"), "write secret");

    #[cfg(unix)]
    {
        ok_or_panic(
            std::os::unix::fs::symlink(&secret_file, repo.path().join("escape_link.txt")),
            "create symlink",
        );
    }

    let cwd = repo.path().to_string_lossy().into_owned();
    assert!(matches!(
        workspace_fs::read_file(&cwd, "../escape.txt", false),
        Err(GitError::OutsideRoot(_))
    ));
    assert!(matches!(
        workspace_fs::write_file(&cwd, "../escape.txt", "oops"),
        Err(GitError::OutsideRoot(_))
    ));
    assert!(matches!(
        workspace_fs::write_file(&cwd, ".git/config", "oops"),
        Err(GitError::OutsideRoot(_))
    ));
    #[cfg(unix)]
    assert!(matches!(
        workspace_fs::read_file(&cwd, "escape_link.txt", false),
        Err(GitError::OutsideRoot(_))
    ));

    let missing = ok_or_panic(
        workspace_fs::read_file(&cwd, "absent.txt", true),
        "allow_missing",
    );
    assert!(!missing.exists);

    ok_or_panic(
        workspace_fs::write_file(&cwd, "nested/new_file.txt", "alpha beta\ngamma\n"),
        "write confined",
    );
    let read_back = ok_or_panic(
        workspace_fs::read_file(&cwd, "nested/new_file.txt", false),
        "read back",
    );
    assert!(read_back.exists);
    assert!(read_back.contents.contains("alpha beta"));

    let (entries, _) = ok_or_panic(
        workspace_fs::search_entries(&cwd, "app", 50, None, false),
        "search entries",
    );
    assert!(entries.iter().any(|e| e.path == "src/app.ts"));

    // Ignored files must not show up in content search.
    let contents = ok_or_panic(
        workspace_fs::search_contents(&cwd, "secret", 50, false, false, false),
        "search contents",
    );
    assert!(contents.matches.is_empty());

    let invalid_re = ok_or_panic(
        workspace_fs::search_contents(&cwd, "[unclosed", 50, false, false, true),
        "invalid regex fallback",
    );
    assert!(invalid_re.regex_fallback_error.is_some());

    ok_or_panic(
        fs::write(repo.path().join("bin.dat"), b"abc\0def"),
        "write binary",
    );
    assert!(matches!(
        workspace_fs::read_file(&cwd, "bin.dat", false),
        Err(GitError::BinaryFile(_))
    ));
}

#[tokio::test]
async fn worktree_create_lock_diff_branch_merge_and_remove_cleanup() {
    let repo = init_test_repo();
    let wt_base = ok_or_panic(tempfile::tempdir(), "worktrees base");
    let runner = GitRunner::new();
    let env = BTreeMap::new();

    // Branch name validation rejects unsafe names.
    assert!(matches!(
        runner.validate_branch_name(repo.path(), &env, "-bad").await,
        Err(GitError::InvalidRef(_))
    ));
    assert!(matches!(
        runner
            .validate_branch_name(repo.path(), &env, "feat..oops")
            .await,
        Err(GitError::InvalidRef(_))
    ));

    let created = ok_or_panic(
        worktree::create_worktree(
            &runner,
            repo.path(),
            &env,
            wt_base.path(),
            "thread-wt-1",
            "main",
            Some("feat/wt-test"),
            Some("main"),
            None,
            false,
        )
        .await,
        "create worktree",
    );
    let wt_path = Path::new(&created.path);
    assert!(wt_path.exists());
    assert_eq!(created.branch, "feat/wt-test");

    // Verify worktree is locked by KingsCode.
    let list_out = ok_or_panic(
        runner
            .run_ok(
                repo.path(),
                &env,
                &["worktree", "list", "--porcelain"],
                true,
                Duration::from_secs(5),
            )
            .await,
        "worktree list",
    );
    assert!(
        list_out
            .stdout_lossy()
            .contains("locked kingscode:thread-wt-1")
    );

    // Create a checkpoint ref in this thread namespace to verify removal cleans it up.
    let head_sha = ok_or_panic(
        runner
            .run_ok(
                wt_path,
                &env,
                &["rev-parse", "HEAD"],
                true,
                Duration::from_secs(5),
            )
            .await,
        "rev-parse HEAD",
    );
    ok_or_panic(
        runner
            .run_ok(
                repo.path(),
                &env,
                &[
                    "update-ref",
                    "refs/kingscode/checkpoints/thread-wt-1/pre-1",
                    head_sha.stdout_lossy().trim(),
                ],
                false,
                Duration::from_secs(5),
            )
            .await,
        "set checkpoint ref",
    );

    // Edit and write untracked file in worktree, inspect status + diff_preview + diff_file_contents.
    ok_or_panic(
        fs::write(wt_path.join("README.md"), "# Hello\nline2\nedited line 3\n"),
        "edit README",
    );
    ok_or_panic(
        fs::write(wt_path.join("untracked.txt"), "brand new\n"),
        "write untracked",
    );

    let st = ok_or_panic(diff::status(&runner, wt_path, &env).await, "git status");
    assert!(st.is_repo);
    assert!(st.has_working_tree_changes);
    assert_eq!(st.ref_name.as_deref(), Some("feat/wt-test"));
    assert!(st.files.iter().any(|f| f.path == "README.md"));
    assert!(st.files.iter().any(|f| f.path == "untracked.txt"));

    let preview = ok_or_panic(
        diff::diff_preview(
            &runner,
            wt_path,
            &env,
            Some("main"),
            None,
            None,
            false,
            Some("working-tree"),
            false,
            None,
        )
        .await,
        "diff preview",
    );
    assert_eq!(preview.len(), 1);
    let src = match preview.first() {
        Some(s) => s,
        None => panic!("expected working-tree diff source"),
    };
    assert!(src.diff.contains("edited line 3"));
    assert!(src.diff.contains("brand new"));

    let contents = ok_or_panic(
        diff::diff_file_contents(
            &runner,
            wt_path,
            &env,
            "working-tree",
            "change",
            None,
            None,
            "README.md",
            "README.md",
        )
        .await,
        "diff file contents",
    );
    assert!(!contents.old_contents.contains("edited line 3"));
    assert!(contents.new_contents.contains("edited line 3"));

    // Merged check before unmerged commit vs after commit.
    assert!(ok_or_panic(
        worktree::is_branch_merged(&runner, repo.path(), &env, "feat/wt-test", Some("main")).await,
        "merged before commit"
    ));

    let commit_out = ok_or_panic(
        diff::run_stacked_action(
            &runner,
            wt_path,
            &env,
            "commit",
            Some("feat: add wt changes"),
            false,
            None,
        )
        .await,
        "commit worktree",
    );
    assert_eq!(commit_out.commit_status, "created");
    assert!(!ok_or_panic(
        worktree::is_branch_merged(&runner, repo.path(), &env, "feat/wt-test", Some("main")).await,
        "unmerged after commit"
    ));

    // Discard test on clean README modification.
    ok_or_panic(
        fs::write(wt_path.join("README.md"), "dirty"),
        "dirty README",
    );
    ok_or_panic(
        diff::discard_file(&runner, wt_path, &env, "README.md").await,
        "discard",
    );
    let restored = ok_or_panic(
        fs::read_to_string(wt_path.join("README.md")),
        "read restored",
    );
    assert!(restored.contains("edited line 3"));

    // Remove worktree, clean checkpoints, force-delete unmerged branch.
    ok_or_panic(
        worktree::remove_worktree(
            &runner,
            repo.path(),
            &env,
            &created.path,
            Some("thread-wt-1"),
            true,
            Some("feat/wt-test"),
            true,
        )
        .await,
        "remove worktree",
    );
    assert!(!wt_path.exists());
    let cp_check = ok_or_panic(
        runner
            .run_ok(
                repo.path(),
                &env,
                &["for-each-ref", "refs/kingscode/checkpoints/thread-wt-1"],
                true,
                Duration::from_secs(5),
            )
            .await,
        "check checkpoint cleanup",
    );
    assert!(cp_check.stdout_lossy().trim().is_empty());
}

#[tokio::test]
async fn setup_script_runner_and_workspace_watcher_work() {
    let repo = init_test_repo();
    let runner = GitRunner::new();
    let env = BTreeMap::new();

    let watcher = WorkspaceWatcher::new();
    let mut rx = watcher.subscribe();
    let watch_key = ok_or_panic(
        watcher
            .watch(&runner, &repo.path().to_string_lossy(), &env)
            .await,
        "watch repo",
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    ok_or_panic(
        fs::write(repo.path().join("README.md"), "changed"),
        "touch README",
    );
    let got_event = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
    assert!(matches!(got_event, Ok(Ok(ref key)) if key == &watch_key));
    watcher.unwatch(&watch_key);
    watcher.shutdown_all();

    let setup_runner = Arc::new(SetupScriptRunner::new());
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let done_holder = Arc::new(parking_lot::Mutex::new(Some(done_tx)));
    let finish_cb: Arc<dyn Fn(Result<(), String>) + Send + Sync> = Arc::new(move |res| {
        if let Some(tx) = done_holder.lock().take() {
            let _ = tx.send(res);
        }
    });
    setup_runner.spawn_setup_script(
        "t-setup-1".to_string(),
        repo.path().to_string_lossy().into_owned(),
        Some("main".to_string()),
        Some("main".to_string()),
        "echo setup_ok".to_string(),
        env,
        finish_cb,
    );
    let res = ok_or_panic(
        tokio::time::timeout(Duration::from_secs(5), done_rx).await,
        "wait setup",
    );
    assert!(matches!(res, Ok(Ok(()))));
    setup_runner.shutdown_all().await;
}

#[tokio::test]
async fn branch_range_diff_preview_on_default_branch_includes_working_tree_and_file_contents() {
    let repo = init_test_repo();
    let runner = GitRunner::new();
    let env = BTreeMap::new();

    ok_or_panic(
        fs::write(
            repo.path().join("README.md"),
            "# Hello\nline2\nBRANCH_RANGE_EDIT\n",
        ),
        "edit README on main",
    );
    ok_or_panic(
        fs::write(repo.path().join("notes.txt"), "untracked note\n"),
        "write untracked note",
    );

    let meta_sources = ok_or_panic(
        diff::diff_preview(
            &runner,
            repo.path(),
            &env,
            None,
            None,
            None,
            false,
            Some("branch-range"),
            true,
            None,
        )
        .await,
        "branch-range metadata_only preview",
    );
    assert_eq!(meta_sources.len(), 1);
    let meta = match meta_sources.first() {
        Some(s) => s,
        None => panic!("expected branch-range source"),
    };
    assert_eq!(meta.kind, "branch-range");
    assert_eq!(meta.base_ref, None);
    assert_eq!(meta.merge_base.as_deref(), Some("HEAD"));
    assert!(meta.patches_deferred);
    assert!(meta.diff.is_empty());
    assert!(meta.files.iter().any(|f| f.path == "README.md"));
    assert!(meta.files.iter().any(|f| f.path == "notes.txt"));

    let empty_sources = ok_or_panic(
        diff::diff_preview(
            &runner,
            repo.path(),
            &env,
            None,
            None,
            None,
            false,
            Some("branch-range"),
            true,
            Some(("nonexistent.txt", None, "branch-range")),
        )
        .await,
        "branch-range empty filter",
    );
    let empty_hash = match empty_sources.first() {
        Some(s) => s.diff_hash.as_str(),
        None => panic!("expected filtered branch-range source"),
    };
    assert_ne!(meta.diff_hash, empty_hash);

    let full_sources = ok_or_panic(
        diff::diff_preview(
            &runner,
            repo.path(),
            &env,
            None,
            None,
            None,
            false,
            Some("branch-range"),
            false,
            Some(("README.md", None, "branch-range")),
        )
        .await,
        "branch-range file filter preview",
    );
    let full = match full_sources.first() {
        Some(s) => s,
        None => panic!("expected filtered branch-range source"),
    };
    assert!(!full.patches_deferred);
    assert!(full.diff.contains("BRANCH_RANGE_EDIT"));
    assert!(!full.diff.contains("untracked note"));

    let contents = ok_or_panic(
        diff::diff_file_contents(
            &runner,
            repo.path(),
            &env,
            "branch-range",
            "change",
            None,
            None,
            "README.md",
            "README.md",
        )
        .await,
        "branch-range diff_file_contents",
    );
    assert!(!contents.old_contents.contains("BRANCH_RANGE_EDIT"));
    assert!(contents.new_contents.contains("BRANCH_RANGE_EDIT"));
}

#[tokio::test]
async fn staged_only_commit_preserves_unstaged_edits_to_the_same_file() {
    let repo = init_test_repo();
    let runner = GitRunner::new();
    let root = repo.path();
    let readme = root.join("README.md");
    ok_or_panic(fs::write(&readme, "selected\n"), "first edit");
    run_git_sync(root, &["add", "README.md"]);
    ok_or_panic(fs::write(&readme, "selected\nremaining\n"), "second edit");
    let context = ok_or_panic(
        diff::prepare_commit_context(&runner, root, Some(&[])).await,
        "staged context",
    );
    assert!(
        context.is_some_and(|value| value.staged_patch.contains("+selected")
            && !value.staged_patch.contains("remaining"))
    );
    let env = BTreeMap::new();
    let outcome = ok_or_panic(
        diff::run_stacked_action(
            &runner,
            root,
            &env,
            "commit",
            Some("partial"),
            false,
            Some(&[]),
        )
        .await,
        "commit staged hunks",
    );
    assert_eq!(outcome.commit_status, "created");
    let committed = ok_or_panic(
        Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["show", "HEAD:README.md"])
            .output(),
        "read committed file",
    );
    assert_eq!(committed.stdout, b"selected\n");
    assert_eq!(
        ok_or_panic(fs::read(&readme), "working tree"),
        b"selected\nremaining\n"
    );
    assert!(matches!(
        diff::run_stacked_action(
            &runner,
            root,
            &env,
            "commit",
            Some("empty"),
            true,
            Some(&[])
        )
        .await,
        Err(GitError::InvalidInput(_))
    ));
    assert_eq!(
        ok_or_panic(fs::read_to_string(root.join(".git/HEAD")), "read branch").trim(),
        "ref: refs/heads/main"
    );
}

#[tokio::test]
async fn selected_commit_paths_are_literal_filenames() {
    let repo = init_test_repo();
    let runner = GitRunner::new();
    for name in ["[id].tsx", "i.tsx"] {
        ok_or_panic(fs::write(repo.path().join(name), "example"), "write route");
    }
    let context = ok_or_panic(
        diff::prepare_commit_context(&runner, repo.path(), Some(&["[id].tsx".to_string()])).await,
        "context for literal path",
    );
    assert_eq!(
        context.map(|value| value.staged_summary),
        Some("A\t[id].tsx".to_string())
    );
}

#[tokio::test]
async fn commit_context_describes_the_commit_without_touching_the_index() {
    let repo = init_test_repo();
    let runner = GitRunner::new();
    ok_or_panic(
        fs::write(repo.path().join("README.md"), "# Hello\nchanged\n"),
        "edit README",
    );
    ok_or_panic(
        fs::write(repo.path().join("new.txt"), "brand new\n"),
        "write new",
    );

    let all = ok_or_panic(
        diff::prepare_commit_context(&runner, repo.path(), None).await,
        "context for all changes",
    );
    let Some(all) = all else {
        panic!("expected changes to commit");
    };
    assert_eq!(all.branch.as_deref(), Some("main"));
    assert_eq!(all.staged_summary, "M\tREADME.md\nA\tnew.txt");
    assert!(all.staged_patch.contains("+changed"));
    assert!(all.staged_patch.contains("+brand new"));

    let only_readme = ok_or_panic(
        diff::prepare_commit_context(&runner, repo.path(), Some(&["README.md".to_string()])).await,
        "context for one path",
    );
    assert_eq!(
        only_readme.map(|context| context.staged_summary),
        Some("M\tREADME.md".to_string())
    );

    // The real index is untouched: the new file is still untracked.
    let status = ok_or_panic(
        Command::new("git")
            .arg("-C")
            .arg(repo.path())
            .args(["status", "--porcelain"])
            .output(),
        "git status",
    );
    assert_eq!(
        String::from_utf8_lossy(&status.stdout),
        " M README.md\n?? new.txt\n"
    );

    run_git_sync(repo.path(), &["checkout", "--", "README.md"]);
    ok_or_panic(fs::remove_file(repo.path().join("new.txt")), "remove new");
    let clean = ok_or_panic(
        diff::prepare_commit_context(&runner, repo.path(), None).await,
        "context for a clean tree",
    );
    assert_eq!(clean, None);
}
