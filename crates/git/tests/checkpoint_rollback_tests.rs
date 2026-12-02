//! Integration tests for per-turn checkpoints, safe rollback, checkpoint diffs, watcher
//! pausing, the common-dir repository mutex, and PR status parsing/caching.

#[cfg(unix)]
use std::collections::HashMap;
use std::fmt::Debug;
use std::fs;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use kingscode_git::checkpoint::worktree_entry_matches_blob;
use kingscode_git::checkpoint::{
    DEFAULT_CHECKPOINT_DIFF_MAX_BYTES, MAX_UNTRACKED_FILE_COUNT, ROLLBACK_DELETE_CONFIRM_THRESHOLD,
    TRASH_RETENTION_MS,
};
#[cfg(unix)]
use kingscode_git::fetch_pr_status;
use kingscode_git::pr::{PR_FORCE_REFRESH_COOLDOWN, PR_STATUS_TTL};
use kingscode_git::{
    CheckpointCaptureResult, GitError, GitPullRequestInfo, GitRunner, PrStatusCache,
    RollbackConfirmationReason, RollbackOutcome, RollbackRequest, WorkspaceWatcher,
    capture_checkpoint, compute_checkpoint_files, compute_checkpoint_unified_diff,
    delete_thread_checkpoint_refs, gc_expired_trash, parse_gh_pr_json, rollback_to_checkpoint,
};

const THREAD: &str = "thread-1";

fn ok_or_panic<T, E: Debug>(res: Result<T, E>, ctx: &str) -> T {
    match res {
        Ok(val) => val,
        Err(err) => panic!("{ctx}: {err:?}"),
    }
}

/// Runs git with a throwaway identity and signing disabled (so repo-level config such as
/// `commit.gpgsign=true` only affects the code under test), returning trimmed stdout.
fn git(cwd: &Path, args: &[&str]) -> String {
    let output = ok_or_panic(
        Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args([
                "-c",
                "user.name=Test User",
                "-c",
                "user.email=test@kingscode.local",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output(),
        "spawn git",
    );
    if !output.status.success() {
        panic!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        ok_or_panic(fs::create_dir_all(parent), "create parent dirs");
    }
    ok_or_panic(fs::write(path, content), "write file");
}

fn read(path: &Path) -> String {
    ok_or_panic(fs::read_to_string(path), "read file")
}

fn init_repo() -> tempfile::TempDir {
    let dir = ok_or_panic(tempfile::tempdir(), "repo tempdir");
    git(dir.path(), &["init", "-q", "-b", "main"]);
    // Windows runners set core.autocrlf=true globally, which would rewrite these LF fixtures.
    git(dir.path(), &["config", "core.autocrlf", "false"]);
    write(&dir.path().join("README.md"), "# Hello\n");
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-q", "-m", "initial"]);
    dir
}

fn commit_all(repo: &Path, message: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", message]);
}

struct Snapshot {
    commit: String,
    head: Option<String>,
    index: Option<String>,
    ref_name: String,
    warning: Option<String>,
}

fn into_snapshot(res: Result<CheckpointCaptureResult, GitError>) -> Snapshot {
    match ok_or_panic(res, "capture checkpoint") {
        CheckpointCaptureResult::Captured {
            head_sha,
            index_tree_sha,
            commit_sha,
            ref_name,
            warning,
        } => Snapshot {
            commit: commit_sha,
            head: head_sha,
            index: index_tree_sha,
            ref_name,
            warning,
        },
        other => panic!("expected Captured, got {other:?}"),
    }
}

async fn capture(runner: &GitRunner, repo: &Path, suffix: &str) -> Snapshot {
    into_snapshot(capture_checkpoint(runner, None, repo, THREAD, suffix).await)
}

fn rollback_request(
    repo: &Path,
    trash: &Path,
    rollback_id: &str,
    target: &Snapshot,
) -> RollbackRequest {
    RollbackRequest {
        repo_path: repo.to_path_buf(),
        thread_id: THREAD.to_string(),
        rollback_id: rollback_id.to_string(),
        trash_root: trash.to_path_buf(),
        target_commit_sha: target.commit.clone(),
        target_head_sha: target.head.clone(),
        target_index_sha: target.index.clone(),
        restore_index: false,
        allow_without_safety_snapshot: false,
        allow_large_delete: false,
    }
}

#[derive(Debug)]
struct RolledBack {
    safety_commit: Option<String>,
    safety_ref: Option<String>,
    head_drifted: bool,
    warning: Option<String>,
    moved: usize,
    restored: usize,
}

fn into_rolled_back(res: Result<RollbackOutcome, GitError>) -> RolledBack {
    match ok_or_panic(res, "rollback") {
        RollbackOutcome::RolledBack {
            safety_commit_sha,
            safety_ref_name,
            head_drifted,
            warning,
            moved_to_trash_count,
            restored_count,
        } => RolledBack {
            safety_commit: safety_commit_sha,
            safety_ref: safety_ref_name,
            head_drifted,
            warning,
            moved: moved_to_trash_count,
            restored: restored_count,
        },
        other => panic!("expected RolledBack, got {other:?}"),
    }
}

fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => match i64::try_from(d.as_millis()) {
            Ok(ms) => ms,
            Err(_) => i64::MAX,
        },
        Err(_) => 0,
    }
}

fn staged_names(repo: &Path) -> String {
    git(repo, &["diff", "--cached", "--name-only"])
}

#[tokio::test]
async fn gitignore_restored_first_and_ignored_files_preserved() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), ".env\nnode_modules/\n");
    write(&root.join("sub/.gitignore"), "secret.txt\n");
    write(&root.join("sub/keep.txt"), "keep\n");
    commit_all(root, "ignore rules");
    write(&root.join(".env"), "SECRET=1\n");
    write(
        &root.join("node_modules/pkg/index.js"),
        "module.exports = 1;\n",
    );
    write(&root.join("sub/secret.txt"), "nested secret\n");

    let pre = capture(&runner, root, "turn-1/pre").await;
    assert_eq!(
        pre.ref_name,
        "refs/kingscode/checkpoints/thread-1/turn-1/pre"
    );

    // The turn deletes both ignore files (exposing ignored files to the safety snapshot),
    // edits a tracked file, and creates a new file.
    ok_or_panic(fs::remove_file(root.join(".gitignore")), "rm .gitignore");
    ok_or_panic(
        fs::remove_file(root.join("sub/.gitignore")),
        "rm sub/.gitignore",
    );
    write(&root.join("README.md"), "# Changed\n");
    write(&root.join("new.txt"), "agent output\n");

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-1", &pre),
        )
        .await,
    );
    assert!(done.safety_commit.is_some());
    assert_eq!(
        done.safety_ref.as_deref(),
        Some("refs/kingscode/checkpoints/thread-1/safety/rb-1")
    );
    assert_eq!(done.moved, 1, "only new.txt is trashed: {done:?}");
    assert_eq!(done.restored, 3);
    assert_eq!(read(&root.join(".gitignore")), ".env\nnode_modules/\n");
    assert_eq!(read(&root.join("sub/.gitignore")), "secret.txt\n");
    assert_eq!(read(&root.join("README.md")), "# Hello\n");
    assert_eq!(read(&root.join(".env")), "SECRET=1\n");
    assert_eq!(
        read(&root.join("node_modules/pkg/index.js")),
        "module.exports = 1;\n"
    );
    assert_eq!(read(&root.join("sub/secret.txt")), "nested secret\n");
    assert!(!root.join("new.txt").exists());
    assert_eq!(read(&trash.path().join("rb-1/new.txt")), "agent output\n");
}

#[tokio::test]
async fn checkpoints_ignore_gpgsign_and_missing_identity() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    git(root, &["config", "commit.gpgsign", "true"]);
    git(
        root,
        &["config", "gpg.program", "/nonexistent/kingscode-gpg"],
    );
    git(root, &["config", "user.useConfigOnly", "true"]);

    let pre = capture(&runner, root, "turn-1-pre").await;
    write(&root.join("README.md"), "# Edited\n");
    let post = capture(&runner, root, "turn-1-post").await;
    assert_ne!(pre.commit, post.commit);
    assert_eq!(
        git(root, &["log", "-1", "--format=%an <%ae>", &post.commit]),
        "KingsCode <checkpoint@kingscode.local>"
    );
    assert_eq!(git(root, &["rev-list", "--count", &post.commit]), "1");

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-gpg", &pre),
        )
        .await,
    );
    assert!(done.safety_commit.is_some());
    assert_eq!(read(&root.join("README.md")), "# Hello\n");
}

#[cfg(unix)]
#[tokio::test]
async fn symlinks_and_type_changes_round_trip_without_following_links() {
    use std::os::unix::fs::symlink;
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join("target.txt"), "target\n");
    ok_or_panic(symlink("target.txt", root.join("link")), "symlink link");
    write(&root.join("plain.txt"), "plain\n");
    commit_all(root, "links");

    let pre = capture(&runner, root, "pre").await;
    ok_or_panic(fs::remove_file(root.join("link")), "rm link");
    write(&root.join("link"), "now a regular file\n");
    ok_or_panic(fs::remove_file(root.join("plain.txt")), "rm plain");
    ok_or_panic(
        symlink("target.txt", root.join("plain.txt")),
        "plain -> symlink",
    );
    ok_or_panic(
        symlink("/etc/hosts", root.join("outside")),
        "outside symlink",
    );

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-ln", &pre),
        )
        .await,
    );
    assert_eq!(done.moved, 3, "{done:?}");
    let link_meta = ok_or_panic(fs::symlink_metadata(root.join("link")), "stat link");
    assert!(link_meta.file_type().is_symlink());
    assert_eq!(
        ok_or_panic(fs::read_link(root.join("link")), "readlink"),
        PathBuf::from("target.txt")
    );
    let plain_meta = ok_or_panic(fs::symlink_metadata(root.join("plain.txt")), "stat plain");
    assert!(plain_meta.is_file());
    assert_eq!(read(&root.join("plain.txt")), "plain\n");
    assert!(fs::symlink_metadata(root.join("outside")).is_err());
    let trashed = ok_or_panic(
        fs::symlink_metadata(trash.path().join("rb-ln/outside")),
        "stat trashed symlink",
    );
    assert!(trashed.file_type().is_symlink());
    assert_eq!(
        read(&trash.path().join("rb-ln/link")),
        "now a regular file\n"
    );

    // TOCTOU guard: symlinks are compared by target bytes, never by the file they point to.
    write(&root.join("a.txt"), "content\n");
    write(&root.join("b.txt"), "content\n");
    ok_or_panic(symlink("a.txt", root.join("l2")), "symlink l2");
    let link_blob = {
        let output = ok_or_panic(
            Command::new("sh")
                .arg("-c")
                .arg("printf a.txt | git hash-object --stdin")
                .current_dir(root)
                .output(),
            "hash link target",
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    let content_blob = git(root, &["hash-object", "a.txt"]);
    let matches = |expected: String| {
        let runner = &runner;
        async move {
            ok_or_panic(
                worktree_entry_matches_blob(runner, root, Path::new("l2"), &expected).await,
                "verify blob",
            )
        }
    };
    assert_eq!(matches(link_blob.clone()).await, Some(true));
    assert_eq!(matches(content_blob).await, Some(false));
    ok_or_panic(fs::remove_file(root.join("l2")), "rm l2");
    ok_or_panic(symlink("b.txt", root.join("l2")), "repoint l2");
    assert_eq!(matches(link_blob.clone()).await, Some(false));
    ok_or_panic(fs::remove_file(root.join("l2")), "rm l2 again");
    assert_eq!(matches(link_blob).await, None);
}

#[tokio::test]
async fn file_directory_collisions_resolve_or_abort_cleanly() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), ".env\n");
    write(&root.join("foo"), "FOO\n");
    commit_all(root, "foo file");

    // A file replaced by a directory holding only snapshot-tracked files rolls back cleanly.
    let pre = capture(&runner, root, "pre-a").await;
    ok_or_panic(fs::remove_file(root.join("foo")), "rm foo");
    write(&root.join("foo/a.txt"), "inside\n");
    write(&root.join("foo/deeper/b.txt"), "deeper\n");
    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-a", &pre),
        )
        .await,
    );
    assert_eq!(done.moved, 2);
    assert_eq!(read(&root.join("foo")), "FOO\n");
    assert_eq!(read(&trash.path().join("rb-a/foo/a.txt")), "inside\n");
    assert_eq!(
        read(&trash.path().join("rb-a/foo/deeper/b.txt")),
        "deeper\n"
    );

    // An ignored file inside the directory is never deleted, so rollback aborts untouched.
    let pre_b = capture(&runner, root, "pre-b").await;
    ok_or_panic(fs::remove_file(root.join("foo")), "rm foo again");
    write(&root.join("foo/a.txt"), "inside\n");
    write(&root.join("foo/.env"), "TOKEN=1\n");
    let res = rollback_to_checkpoint(
        &runner,
        None,
        &rollback_request(root, trash.path(), "rb-b", &pre_b),
    )
    .await;
    match res {
        Err(GitError::CommandFailed(msg)) => {
            assert!(msg.contains("foo/.env"), "unexpected message: {msg}");
            assert!(msg.contains("move it aside"), "unexpected message: {msg}");
        }
        other => panic!("expected collision error, got {other:?}"),
    }
    assert_eq!(read(&root.join("foo/a.txt")), "inside\n");
    assert_eq!(read(&root.join("foo/.env")), "TOKEN=1\n");
    assert!(!trash.path().join("rb-b").exists());
}

/// H1: an ignored file sitting where a restored ignore file needs a directory is never
/// unlinked, whether rollback stops for confirmation or for the collision.
#[tokio::test]
async fn ignore_rule_restore_never_unlinks_blocking_ignored_file() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), ".env\n");
    write(&root.join("sub/.gitignore"), "secret.txt\n");
    commit_all(root, "nested ignore rules");
    let pre = capture(&runner, root, "pre").await;

    ok_or_panic(fs::remove_dir_all(root.join("sub")), "rm sub dir");
    write(&root.join(".gitignore"), ".env\nsub\n");
    write(&root.join("sub"), "PRECIOUS\n");
    let count = ROLLBACK_DELETE_CONFIRM_THRESHOLD + 1;
    for i in 0..count {
        write(&root.join(format!("gen/f{i}.txt")), "generated\n");
    }

    match ok_or_panic(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-confirm", &pre),
        )
        .await,
        "rollback",
    ) {
        RollbackOutcome::NeedsConfirmation { reason, .. } => {
            assert_eq!(reason, RollbackConfirmationReason::TooManyDeletions);
        }
        other => panic!("expected NeedsConfirmation, got {other:?}"),
    }
    assert_eq!(read(&root.join("sub")), "PRECIOUS\n");
    assert_eq!(read(&root.join(".gitignore")), ".env\nsub\n");
    assert!(!trash.path().join("rb-confirm").exists());

    let mut confirmed = rollback_request(root, trash.path(), "rb-collide", &pre);
    confirmed.allow_large_delete = true;
    match rollback_to_checkpoint(&runner, None, &confirmed).await {
        Err(GitError::CommandFailed(msg)) => {
            assert!(msg.contains("'sub'"), "unexpected message: {msg}");
        }
        other => panic!("expected collision error, got {other:?}"),
    }
    assert_eq!(read(&root.join("sub")), "PRECIOUS\n");
    assert_eq!(read(&root.join(".gitignore")), ".env\nsub\n");
    assert!(root.join("gen/f0.txt").exists());
    assert!(!trash.path().join("rb-collide").exists());
}

/// H1: an on-disk ignore file the snapshot lacks (under an ignored directory) survives a
/// declined rollback, and lands in the trash when the rollback is confirmed.
#[tokio::test]
async fn ignored_on_disk_ignore_file_survives_declined_rollback() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), "vendor/\n");
    write(&root.join("vendor/x/.gitignore"), "target\n");
    git(root, &["add", "-f", "vendor/x/.gitignore"]);
    commit_all(root, "vendored ignore file");
    let pre = capture(&runner, root, "pre").await;

    git(root, &["rm", "--cached", "-q", "vendor/x/.gitignore"]);
    write(&root.join("vendor/x/.gitignore"), "user rules\n");
    let count = ROLLBACK_DELETE_CONFIRM_THRESHOLD + 1;
    for i in 0..count {
        write(&root.join(format!("gen/f{i}.txt")), "generated\n");
    }

    match ok_or_panic(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-vendor", &pre),
        )
        .await,
        "rollback",
    ) {
        RollbackOutcome::NeedsConfirmation { reason, .. } => {
            assert_eq!(reason, RollbackConfirmationReason::TooManyDeletions);
        }
        other => panic!("expected NeedsConfirmation, got {other:?}"),
    }
    assert_eq!(read(&root.join("vendor/x/.gitignore")), "user rules\n");
    assert!(!trash.path().join("rb-vendor").exists());

    let mut confirmed = rollback_request(root, trash.path(), "rb-vendor", &pre);
    confirmed.allow_large_delete = true;
    let done = into_rolled_back(rollback_to_checkpoint(&runner, None, &confirmed).await);
    assert_eq!(done.moved, count + 1, "{done:?}");
    assert_eq!(read(&root.join("vendor/x/.gitignore")), "target\n");
    assert_eq!(
        read(&trash.path().join("rb-vendor/vendor/x/.gitignore")),
        "user rules\n"
    );
}

/// M1: a nested ignore file added since the checkpoint cannot un-ignore files the target's
/// rules ignore; it is trashed and the ignored file stays.
#[tokio::test]
async fn added_nested_ignore_file_cannot_unignore_files() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), ".env\n");
    commit_all(root, "ignore env");
    let pre = capture(&runner, root, "pre").await;

    write(&root.join("app/.gitignore"), "!.env\n");
    write(&root.join("app/.env"), "SECRET=1\n");

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-m1", &pre),
        )
        .await,
    );
    assert_eq!(done.moved, 1, "only app/.gitignore is trashed: {done:?}");
    assert!(!root.join("app/.gitignore").exists());
    assert_eq!(read(&root.join("app/.env")), "SECRET=1\n");
    assert_eq!(read(&trash.path().join("rb-m1/app/.gitignore")), "!.env\n");
}

#[cfg(unix)]
#[tokio::test]
async fn non_utf8_filenames_survive_capture_trash_and_restore() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    let tracked = OsString::from_vec(b"caf\xe9.txt".to_vec());
    let added = OsString::from_vec(b"new\xff.txt".to_vec());
    if let Err(err) = fs::write(root.join(&tracked), "v1\n") {
        // APFS (macOS) rejects non-UTF-8 names; the scenario is exercised on Linux.
        eprintln!("skipping non-UTF-8 test: filesystem rejected name: {err}");
        return;
    }
    commit_all(root, "latin1 name");
    let pre = capture(&runner, root, "pre").await;
    write(&root.join(&tracked), "v2\n");
    write(&root.join(&added), "added\n");
    let post = capture(&runner, root, "post").await;
    let files = ok_or_panic(
        compute_checkpoint_files(&runner, root, &pre.commit, &post.commit).await,
        "checkpoint files",
    );
    assert_eq!(files.len(), 2);

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-u", &pre),
        )
        .await,
    );
    assert_eq!(done.moved, 1);
    assert_eq!(read(&root.join(&tracked)), "v1\n");
    assert!(fs::symlink_metadata(root.join(&added)).is_err());
    assert_eq!(read(&trash.path().join("rb-u").join(&added)), "added\n");
}

// `*`, `:` and `?` are not allowed in Windows filenames.
#[cfg(unix)]
#[tokio::test]
async fn pathspec_magic_filenames_are_literal() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join("a.rs"), "fn a() {}\n");
    write(&root.join("keep"), "keep\n");
    write(&root.join("foo"), "foo\n");
    write(&root.join("*.txt"), "literal star v1\n");
    write(&root.join("real.txt"), "real v1\n");
    commit_all(root, "tracked files");

    let pre = capture(&runner, root, "pre").await;
    let hostile = ["*.rs", ":!keep", "--upload-pack=evil", ":/foo"];
    for name in hostile {
        write(&root.join(name), "hostile\n");
    }
    write(&root.join("*.txt"), "literal star v2\n");
    let mut add_args = vec!["--literal-pathspecs", "add", "--"];
    add_args.extend(hostile);
    git(root, &add_args);
    assert_eq!(staged_names(root).lines().count(), 4);

    let mut req = rollback_request(root, trash.path(), "rb-p", &pre);
    req.restore_index = true;
    let done = into_rolled_back(rollback_to_checkpoint(&runner, None, &req).await);
    assert_eq!(done.moved, 4, "{done:?}");
    assert_eq!(done.restored, 1);
    for name in hostile {
        assert!(!root.join(name).exists(), "{name} should be trashed");
        assert_eq!(read(&trash.path().join("rb-p").join(name)), "hostile\n");
    }
    assert!(!root.join(":").exists(), "emptied ':' directory is pruned");
    // Globs/magic were not expanded: other tracked files and the index are untouched.
    assert_eq!(staged_names(root), "");
    assert_eq!(read(&root.join("*.txt")), "literal star v1\n");
    assert_eq!(read(&root.join("real.txt")), "real v1\n");
    assert_eq!(read(&root.join("a.rs")), "fn a() {}\n");
    assert_eq!(read(&root.join("keep")), "keep\n");
    let tracked = git(root, &["ls-files"]);
    for name in ["a.rs", "keep", "foo", "real.txt"] {
        assert!(tracked.lines().any(|l| l == name), "{name} still tracked");
    }
}

/// Stages `staged.txt`, checkpoints, then unstages it, stages `new.txt` and edits the file.
async fn staged_index_scenario(runner: &GitRunner, root: &Path) -> Snapshot {
    write(&root.join("staged.txt"), "base\n");
    commit_all(root, "staged base");
    write(&root.join("staged.txt"), "staged-change\n");
    git(root, &["add", "staged.txt"]);
    let pre = capture(runner, root, "pre").await;
    assert!(pre.index.is_some());
    git(root, &["reset", "-q", "--", "staged.txt"]);
    write(&root.join("staged.txt"), "turn edit\n");
    write(&root.join("new.txt"), "new\n");
    git(root, &["add", "new.txt"]);
    pre
}

#[tokio::test]
async fn staged_index_is_restored_only_when_requested_and_head_unchanged() {
    let runner = GitRunner::new();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");

    let repo = init_repo();
    let root = repo.path();
    let pre = staged_index_scenario(&runner, root).await;
    let mut req = rollback_request(root, trash.path(), "rb-idx", &pre);
    req.restore_index = true;
    let done = into_rolled_back(rollback_to_checkpoint(&runner, None, &req).await);
    assert!(!done.head_drifted);
    assert_eq!(read(&root.join("staged.txt")), "staged-change\n");
    assert!(!root.join("new.txt").exists());
    assert_eq!(staged_names(root), "staged.txt");
    assert_eq!(git(root, &["ls-files", "new.txt"]), "");
    assert_eq!(git(root, &["diff", "--name-only"]), "");

    let repo_keep = init_repo();
    let root_keep = repo_keep.path();
    let pre_keep = staged_index_scenario(&runner, root_keep).await;
    let req_keep = rollback_request(root_keep, trash.path(), "rb-keep", &pre_keep);
    let done_keep = into_rolled_back(rollback_to_checkpoint(&runner, None, &req_keep).await);
    assert!(!done_keep.head_drifted);
    assert_eq!(read(&root_keep.join("staged.txt")), "staged-change\n");
    assert_eq!(staged_names(root_keep), "new.txt");

    let repo_drift = init_repo();
    let root_drift = repo_drift.path();
    let pre_drift = capture(&runner, root_drift, "pre").await;
    write(&root_drift.join("README.md"), "# Committed during turn\n");
    commit_all(root_drift, "agent commit");
    let head_after_commit = git(root_drift, &["rev-parse", "HEAD"]);
    let mut req_drift = rollback_request(root_drift, trash.path(), "rb-drift", &pre_drift);
    req_drift.restore_index = true;
    let done_drift = into_rolled_back(rollback_to_checkpoint(&runner, None, &req_drift).await);
    assert!(done_drift.head_drifted);
    let warning = match done_drift.warning {
        Some(w) => w,
        None => String::new(),
    };
    assert!(warning.contains("HEAD has moved"), "warning: {warning}");
    assert_eq!(read(&root_drift.join("README.md")), "# Hello\n");
    assert_eq!(git(root_drift, &["rev-parse", "HEAD"]), head_after_commit);
    assert_eq!(staged_names(root_drift), "");
}

#[tokio::test]
async fn oversized_untracked_files_are_skipped_with_warning() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    let pre = capture(&runner, root, "pre").await;
    let big = ok_or_panic(fs::File::create(root.join("big.bin")), "create big file");
    ok_or_panic(big.set_len(26 * 1024 * 1024), "grow big file");
    drop(big);
    write(&root.join("small.txt"), "small\n");

    let post = capture(&runner, root, "post").await;
    let warning = match post.warning {
        Some(w) => w,
        None => panic!("expected oversized warning"),
    };
    assert!(warning.contains("big.bin"), "warning: {warning}");
    let tree = git(root, &["ls-tree", "-r", "--name-only", &post.commit]);
    assert!(tree.lines().any(|l| l == "small.txt"));
    assert!(!tree.lines().any(|l| l == "big.bin"));

    let done = into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            None,
            &rollback_request(root, trash.path(), "rb-big", &pre),
        )
        .await,
    );
    assert_eq!(done.moved, 1);
    assert!(!root.join("small.txt").exists());
    let big_meta = ok_or_panic(fs::metadata(root.join("big.bin")), "big file kept");
    assert_eq!(big_meta.len(), 26 * 1024 * 1024);
}

#[tokio::test]
async fn too_many_untracked_files_abort_capture_and_gate_rollback() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    let pre = capture(&runner, root, "pre").await;
    write(&root.join("README.md"), "# Edited\n");
    let many = root.join("many");
    ok_or_panic(fs::create_dir_all(&many), "mkdir many");
    let total = MAX_UNTRACKED_FILE_COUNT + 1;
    for i in 0..total {
        ok_or_panic(fs::write(many.join(format!("f{i}.txt")), "x"), "write many");
    }

    match ok_or_panic(
        capture_checkpoint(&runner, None, root, THREAD, "post").await,
        "capture",
    ) {
        CheckpointCaptureResult::Aborted {
            untracked_count, ..
        } => assert_eq!(untracked_count, total),
        other => panic!("expected Aborted, got {other:?}"),
    }

    let req = rollback_request(root, trash.path(), "rb-many", &pre);
    match ok_or_panic(
        rollback_to_checkpoint(&runner, None, &req).await,
        "rollback",
    ) {
        RollbackOutcome::NeedsConfirmation { reason, .. } => {
            assert_eq!(reason, RollbackConfirmationReason::SafetySnapshotAborted);
        }
        other => panic!("expected NeedsConfirmation, got {other:?}"),
    }
    assert_eq!(read(&root.join("README.md")), "# Edited\n");

    let mut forced = rollback_request(root, trash.path(), "rb-many2", &pre);
    forced.allow_without_safety_snapshot = true;
    let done = into_rolled_back(rollback_to_checkpoint(&runner, None, &forced).await);
    assert!(done.safety_commit.is_none());
    assert!(done.warning.is_some());
    assert_eq!(read(&root.join("README.md")), "# Hello\n");
    assert!(
        many.join("f0.txt").exists(),
        "untracked files are left in place"
    );
}

#[tokio::test]
async fn large_deletions_need_confirmation_and_trash_is_garbage_collected() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    write(&root.join(".gitignore"), "*.log\n");
    commit_all(root, "ignore logs");
    let pre = capture(&runner, root, "pre").await;

    ok_or_panic(fs::remove_file(root.join(".gitignore")), "rm .gitignore");
    let count = ROLLBACK_DELETE_CONFIRM_THRESHOLD + 1;
    for i in 0..count {
        write(&root.join(format!("gen/nested/f{i}.txt")), "generated\n");
    }

    let req = rollback_request(root, trash.path(), "rb-large", &pre);
    match ok_or_panic(
        rollback_to_checkpoint(&runner, None, &req).await,
        "rollback",
    ) {
        RollbackOutcome::NeedsConfirmation {
            reason,
            affected_paths,
            ..
        } => {
            assert_eq!(reason, RollbackConfirmationReason::TooManyDeletions);
            assert_eq!(affected_paths.len(), count);
        }
        other => panic!("expected NeedsConfirmation, got {other:?}"),
    }
    // Declining leaves the worktree exactly as it was, including the restored ignore file.
    assert!(!root.join(".gitignore").exists());
    assert!(root.join("gen/nested/f0.txt").exists());

    let mut confirmed = rollback_request(root, trash.path(), "rb-large", &pre);
    confirmed.allow_large_delete = true;
    let done = into_rolled_back(rollback_to_checkpoint(&runner, None, &confirmed).await);
    assert_eq!(done.moved, count);
    assert!(!root.join("gen").exists(), "emptied directories are pruned");
    assert_eq!(read(&root.join(".gitignore")), "*.log\n");
    assert_eq!(
        read(&trash.path().join("rb-large/gen/nested/f0.txt")),
        "generated\n"
    );

    let now = now_ms();
    assert_eq!(
        ok_or_panic(
            gc_expired_trash(trash.path(), now, TRASH_RETENTION_MS),
            "gc now"
        ),
        0
    );
    let eight_days_ms = 8 * 24 * 60 * 60 * 1000;
    assert_eq!(
        ok_or_panic(
            gc_expired_trash(trash.path(), now + eight_days_ms, TRASH_RETENTION_MS),
            "gc later"
        ),
        1
    );
    assert!(!trash.path().join("rb-large").exists());
    assert_eq!(
        ok_or_panic(
            gc_expired_trash(&trash.path().join("missing"), now, TRASH_RETENTION_MS),
            "gc missing root"
        ),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn linked_worktrees_share_one_repo_mutex() {
    let base = ok_or_panic(tempfile::tempdir(), "base tempdir");
    let main = base.path().join("main");
    ok_or_panic(fs::create_dir_all(&main), "mkdir main");
    git(&main, &["init", "-q", "-b", "main"]);
    write(&main.join("README.md"), "# Hello\n");
    commit_all(&main, "initial");
    let linked = base.path().join("linked");
    let linked_str = linked.to_string_lossy().into_owned();
    git(
        &main,
        &["worktree", "add", "-q", "-b", "feature", &linked_str],
    );

    let runner = Arc::new(GitRunner::new());
    let held = runner.lock_repo(&main).await;
    let blocked = tokio::time::timeout(Duration::from_millis(200), runner.lock_repo(&linked)).await;
    assert!(
        blocked.is_err(),
        "linked worktree must wait for the shared lock"
    );
    drop(held);
    let acquired = tokio::time::timeout(Duration::from_secs(5), runner.lock_repo(&linked)).await;
    assert!(acquired.is_ok());
    drop(acquired);

    let mut tasks = Vec::new();
    for i in 0..8 {
        let runner = Arc::clone(&runner);
        let path = if i % 2 == 0 {
            main.clone()
        } else {
            linked.clone()
        };
        write(&path.join(format!("file{i}.txt")), "data\n");
        tasks.push(tokio::spawn(async move {
            capture_checkpoint(&runner, None, &path, &format!("thread-{i}"), "pre").await
        }));
    }
    for task in tasks {
        let res = ok_or_panic(task.await, "join capture");
        into_snapshot(res);
    }
    let refs = git(
        &main,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/kingscode/checkpoints/",
        ],
    );
    assert_eq!(refs.lines().count(), 8);

    let deleted = ok_or_panic(
        delete_thread_checkpoint_refs(&runner, &linked, "thread-1").await,
        "delete refs",
    );
    assert_eq!(deleted, 1);
    let refs_after = git(
        &main,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/kingscode/checkpoints/",
        ],
    );
    assert_eq!(refs_after.lines().count(), 7);
}

#[tokio::test]
async fn checkpoint_files_and_unified_diff() {
    let repo = init_repo();
    let root = repo.path();
    let runner = GitRunner::new();
    let long_text: String = (0..20).map(|i| format!("line {i}\n")).collect();
    write(&root.join("mod.txt"), "a\nb\n");
    write(&root.join("del.txt"), "gone\n");
    write(&root.join("old.txt"), &long_text);
    write(&root.join("ws.txt"), "x y\n");
    commit_all(root, "diff base");

    let pre = capture(&runner, root, "pre").await;
    write(&root.join("mod.txt"), "a\nc\n");
    ok_or_panic(fs::remove_file(root.join("del.txt")), "rm del");
    ok_or_panic(
        fs::rename(root.join("old.txt"), root.join("new.txt")),
        "rename",
    );
    ok_or_panic(
        fs::write(root.join("bin.dat"), [0u8, 1, 2, 0, 255]),
        "write binary",
    );
    write(&root.join("added.txt"), "x\n");
    write(&root.join("ws.txt"), "x   y\n");
    let post = capture(&runner, root, "post").await;

    let files = ok_or_panic(
        compute_checkpoint_files(&runner, root, &pre.commit, &post.commit).await,
        "checkpoint files",
    );
    let find = |path: &str| match files.iter().find(|f| f.path == path) {
        Some(f) => (f.kind.clone(), f.additions, f.deletions),
        None => panic!("missing {path} in {files:?}"),
    };
    assert_eq!(find("mod.txt"), ("modified".to_string(), 1, 1));
    assert_eq!(find("del.txt"), ("deleted".to_string(), 0, 1));
    assert_eq!(find("new.txt"), ("renamed".to_string(), 0, 0));
    assert_eq!(find("bin.dat"), ("added".to_string(), 0, 0));
    assert_eq!(find("added.txt"), ("added".to_string(), 1, 0));
    assert_eq!(files.len(), 6);

    // User prefix config must not change the `a/` / `b/` headers the UI parses.
    git(root, &["config", "diff.noprefix", "true"]);
    git(root, &["config", "diff.mnemonicPrefix", "true"]);
    let (full, truncated) = ok_or_panic(
        compute_checkpoint_unified_diff(
            &runner,
            root,
            &pre.commit,
            &post.commit,
            false,
            DEFAULT_CHECKPOINT_DIFF_MAX_BYTES,
        )
        .await,
        "full diff",
    );
    assert!(!truncated);
    assert!(full.contains("diff --git a/mod.txt b/mod.txt"));
    assert!(full.contains("+x   y"));
    let (no_ws, _) = ok_or_panic(
        compute_checkpoint_unified_diff(&runner, root, &pre.commit, &post.commit, true, 1 << 20)
            .await,
        "whitespace-insensitive diff",
    );
    assert!(!no_ws.contains("+x   y"));
    let (short, short_truncated) = ok_or_panic(
        compute_checkpoint_unified_diff(&runner, root, &pre.commit, &post.commit, false, 20).await,
        "truncated diff",
    );
    assert!(short_truncated);
    assert!(short.ends_with("\n\n[truncated]"));
    assert_eq!(short.len(), 20 + "\n\n[truncated]".len());

    let injected =
        compute_checkpoint_files(&runner, root, "--output=/tmp/pwned", &post.commit).await;
    assert!(matches!(injected, Err(GitError::InvalidInput(_))));
}

#[tokio::test]
async fn capture_skips_non_repositories_and_rejects_bad_ids() {
    let runner = GitRunner::new();
    let plain = ok_or_panic(tempfile::tempdir(), "plain tempdir");
    match ok_or_panic(
        capture_checkpoint(&runner, None, plain.path(), THREAD, "pre").await,
        "capture",
    ) {
        CheckpointCaptureResult::Skipped { .. } => {}
        other => panic!("expected Skipped, got {other:?}"),
    }
    let repo = init_repo();
    let bad = capture_checkpoint(&runner, None, repo.path(), "../evil", "pre").await;
    assert!(matches!(bad, Err(GitError::InvalidInput(_))));
    let bad_suffix = capture_checkpoint(&runner, None, repo.path(), THREAD, "a//b").await;
    assert!(matches!(bad_suffix, Err(GitError::InvalidInput(_))));

    // Unborn repository: no HEAD, no index, still checkpointable.
    let fresh = ok_or_panic(tempfile::tempdir(), "fresh tempdir");
    git(fresh.path(), &["init", "-q", "-b", "main"]);
    write(&fresh.path().join("first.txt"), "first\n");
    let snap = into_snapshot(capture_checkpoint(&runner, None, fresh.path(), THREAD, "pre").await);
    assert!(snap.head.is_none());
    assert!(snap.index.is_none());
    assert_eq!(
        git(fresh.path(), &["status", "--porcelain"]),
        "?? first.txt"
    );
}

#[tokio::test]
async fn watcher_pause_guards_nest_and_resume() {
    let watcher = WorkspaceWatcher::new();
    let dir = ok_or_panic(tempfile::tempdir(), "watch tempdir");
    let sub = dir.path().join("sub");
    ok_or_panic(fs::create_dir_all(&sub), "mkdir sub");
    assert!(!watcher.is_paused(dir.path()));
    let first = watcher.pause(dir.path());
    let second = watcher.pause(dir.path());
    assert!(watcher.is_paused(dir.path()));
    assert!(
        watcher.is_paused(&sub),
        "subdirectories of a paused root are paused"
    );
    drop(first);
    assert!(watcher.is_paused(dir.path()));
    drop(second);
    assert!(!watcher.is_paused(dir.path()));
    assert!(!watcher.is_paused(&sub));
}

#[tokio::test]
async fn rollback_pauses_watcher_and_resumes_after() {
    let repo = init_repo();
    let root = repo.path();
    let trash = ok_or_panic(tempfile::tempdir(), "trash tempdir");
    let runner = GitRunner::new();
    let watcher = WorkspaceWatcher::new();
    let pre = into_snapshot(capture_checkpoint(&runner, Some(&watcher), root, THREAD, "pre").await);
    write(&root.join("README.md"), "# Edited\n");
    into_rolled_back(
        rollback_to_checkpoint(
            &runner,
            Some(&watcher),
            &rollback_request(root, trash.path(), "rb-w", &pre),
        )
        .await,
    );
    assert!(!watcher.is_paused(root));
    assert_eq!(read(&root.join("README.md")), "# Hello\n");
}

#[test]
fn parses_gh_pr_json_variants() {
    let open = br#"{"number":42,"title":"Add feature","url":"https://github.com/o/r/pull/42","baseRefName":"main","headRefName":"feature","state":"OPEN","isDraft":true,"updatedAt":"2026-11-01T10:00:00Z"}"#;
    assert_eq!(
        parse_gh_pr_json(open),
        Some(GitPullRequestInfo {
            number: 42,
            title: "Add feature".to_string(),
            url: "https://github.com/o/r/pull/42".to_string(),
            base_ref: "main".to_string(),
            head_ref: "feature".to_string(),
            state: "open".to_string(),
            is_draft: true,
            updated_at: Some("2026-11-01T10:00:00Z".to_string()),
        })
    );
    let merged = br#"{"number":7,"title":"t","url":"u","baseRefName":"main","headRefName":"f","state":"MERGED"}"#;
    match parse_gh_pr_json(merged) {
        Some(info) => {
            assert_eq!(info.state, "merged");
            assert!(!info.is_draft);
            assert!(info.updated_at.is_none());
        }
        None => panic!("merged PR should parse"),
    }
    let closed = br#"{"number":8,"title":"t","url":"u","baseRefName":"main","headRefName":"f","state":"CLOSED","isDraft":false}"#;
    assert_eq!(
        parse_gh_pr_json(closed).map(|i| i.state),
        Some("closed".to_string())
    );
    assert!(parse_gh_pr_json(br#"{"number":1,"title":"t","url":"u","baseRefName":"m","headRefName":"f","state":"WEIRD"}"#).is_none());
    assert!(parse_gh_pr_json(br#"{"title":"no number"}"#).is_none());
    assert!(parse_gh_pr_json(b"not json").is_none());
    assert!(parse_gh_pr_json(b"[]").is_none());
}

#[test]
fn pr_status_cache_honors_ttl_and_force_refresh_cooldown() {
    let cache = PrStatusCache::new();
    let dir = ok_or_panic(tempfile::tempdir(), "cache tempdir");
    let start = Instant::now();
    let at = |offset: Duration| match start.checked_add(offset) {
        Some(t) => t,
        None => panic!("instant overflow"),
    };
    assert!(cache.lookup_at(dir.path(), "main", false, start).is_none());
    cache.store_at(dir.path(), "main", None, start);
    assert_eq!(
        cache.lookup_at(dir.path(), "main", false, at(Duration::from_secs(30))),
        Some(None)
    );
    assert!(
        cache
            .lookup_at(dir.path(), "main", false, at(PR_STATUS_TTL))
            .is_none()
    );
    // Forced refreshes reuse entries younger than the cooldown, then refetch.
    assert_eq!(
        cache.lookup_at(dir.path(), "main", true, at(Duration::from_secs(1))),
        Some(None)
    );
    assert!(
        cache
            .lookup_at(dir.path(), "main", true, at(PR_FORCE_REFRESH_COOLDOWN))
            .is_none()
    );
    assert!(cache.lookup_at(dir.path(), "other", false, start).is_none());
    cache.invalidate_repo(dir.path());
    assert!(cache.lookup_at(dir.path(), "main", false, start).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn fetch_pr_status_skips_unpushed_branches_and_caches_gh_results() {
    use std::os::unix::fs::PermissionsExt;
    let repo = init_repo();
    let root = repo.path();
    let runner = GitRunner::new();
    let cache = PrStatusCache::new();
    let bin = ok_or_panic(tempfile::tempdir(), "fake bin");
    let marker = bin.path().join("gh-calls.log");
    let script = bin.path().join("gh");
    write(
        &script,
        "#!/bin/sh\necho call >> \"$MARKER\"\ncat <<'EOF'\n{\"number\":5,\"title\":\"Fake\",\"url\":\"https://github.com/o/r/pull/5\",\"baseRefName\":\"main\",\"headRefName\":\"main\",\"state\":\"OPEN\",\"isDraft\":false,\"updatedAt\":null}\nEOF\n",
    );
    ok_or_panic(
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)),
        "chmod gh",
    );
    let mut env_map = HashMap::new();
    env_map.insert(
        "PATH".to_string(),
        format!("{}:/usr/bin:/bin", bin.path().display()),
    );
    env_map.insert("MARKER".to_string(), marker.to_string_lossy().into_owned());
    let calls = || match fs::read_to_string(&marker) {
        Ok(text) => text.lines().count(),
        Err(_) => 0,
    };

    let unpushed = ok_or_panic(
        fetch_pr_status(&runner, &cache, root, &env_map, false).await,
        "fetch unpushed",
    );
    assert!(unpushed.is_none());
    assert_eq!(calls(), 0, "gh must not run for a branch without upstream");

    let remote = ok_or_panic(tempfile::tempdir(), "remote tempdir");
    git(remote.path(), &["init", "-q", "--bare"]);
    let remote_str = remote.path().to_string_lossy().into_owned();
    git(root, &["remote", "add", "origin", &remote_str]);
    git(root, &["push", "-q", "-u", "origin", "main"]);

    let pushed = ok_or_panic(
        fetch_pr_status(&runner, &cache, root, &env_map, false).await,
        "fetch pushed",
    );
    assert_eq!(pushed.map(|pr| pr.number), Some(5));
    assert_eq!(calls(), 1);
    let cached = ok_or_panic(
        fetch_pr_status(&runner, &cache, root, &env_map, true).await,
        "fetch forced within cooldown",
    );
    assert_eq!(cached.map(|pr| pr.state), Some("open".to_string()));
    assert_eq!(
        calls(),
        1,
        "forced refresh within cooldown is served from cache"
    );

    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["checkout", "-q", "--detach", &head]);
    let detached = ok_or_panic(
        fetch_pr_status(&runner, &cache, root, &env_map, false).await,
        "fetch detached",
    );
    assert!(detached.is_none());
}
