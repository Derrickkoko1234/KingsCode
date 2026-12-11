//! A bot's home folder: what the bot is told to be, what it remembers, and where it keeps its
//! working files.
//!
//! Every bot owns one folder under `<data_dir>/bots/<slug>/`, and its chats use that folder as
//! their working directory, so the bot sees the same files in every chat:
//!
//! ```text
//! <data_dir>/bots/<slug>/
//!   SOUL.md              who the bot is, purpose, rules, style (the user can edit)
//!   MEMORY.md            durable notes the bot keeps
//!   memory/journal/YYYY-MM-DD.md
//!   skills/
//!   files/               reports, saved webhook payloads
//! ```
//!
//! Nothing here deletes user files: deleting a bot retires its folder to `bots/.deleted/`.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kingscode_protocol::BotHomeFile;
use tokio::io::AsyncWriteExt;

/// The largest SOUL.md or MEMORY.md the daemon writes; the UI asks the user to trim past this.
pub(crate) const MAX_HOME_FILE_BYTES: usize = 64 * 1024;

/// One memory note is a single short line, not a paragraph.
const MAX_MEMORY_NOTE_CHARS: usize = 1000;

/// The folder every bot home lives in.
pub(crate) fn bots_root(data_dir: &Path) -> PathBuf {
    data_dir.join("bots")
}

/// Whether `slug` is safe to use as a single path component: 1–40 lowercase ASCII letters,
/// digits or dashes, starting with a letter or digit. `..`, `/`, empty strings and uppercase
/// names are rejected so a slug can never escape `bots_root`.
pub(crate) fn is_valid_slug(slug: &str) -> bool {
    let mut chars = slug.chars();
    let first = match chars.next() {
        Some(first) => first,
        None => return false,
    };
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    if slug.chars().count() > 40 {
        return false;
    }
    chars.all(|character| {
        character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
    })
}

/// The home folder of the bot named by `slug`, validating the slug first.
pub(crate) fn bot_home_path(data_dir: &Path, slug: &str) -> Result<PathBuf, String> {
    if !is_valid_slug(slug) {
        return Err(format!(
            "invalid bot slug '{slug}': use 1-40 lowercase letters, digits or dashes"
        ));
    }
    Ok(bots_root(data_dir).join(slug))
}

/// Creates the bot's home layout and seeds SOUL.md and MEMORY.md when they are missing, then
/// returns the home path. Existing files are never overwritten, so an edited SOUL.md survives.
pub(crate) async fn ensure_bot_home(
    data_dir: &Path,
    slug: &str,
    name: &str,
    purpose: &str,
) -> Result<PathBuf, String> {
    let home = match bot_home_path(data_dir, slug) {
        Ok(home) => home,
        Err(err) => return Err(err),
    };
    for folder in [
        home.clone(),
        home.join("memory").join("journal"),
        home.join("skills"),
        home.join("files"),
    ] {
        if let Err(err) = tokio::fs::create_dir_all(&folder).await {
            return Err(format!(
                "failed to create bot home folder {}: {err}",
                folder.display()
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) =
            tokio::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).await
        {
            return Err(format!(
                "failed to set 0700 permissions on bot home {}: {err}",
                home.display()
            ));
        }
    }
    if let Err(err) = write_if_missing(&home, BotHomeFile::Soul, &soul_seed(name, purpose)).await {
        return Err(err);
    }
    if let Err(err) = write_if_missing(&home, BotHomeFile::Memory, "# Memory\n").await {
        return Err(err);
    }
    Ok(home)
}

/// Reads one of the bot's home files. A missing file reads as the empty string, because a new
/// bot may not have one yet.
pub(crate) async fn read_home_file(home: &Path, file: BotHomeFile) -> Result<String, String> {
    let path = home.join(file_name(file));
    match tokio::fs::read_to_string(&path).await {
        Ok(content) => Ok(content),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(err) => Err(format!("failed to read {}: {err}", path.display())),
    }
}

/// Replaces one of the bot's home files, refusing anything past the size cap. The write goes to
/// a temporary file in the same folder and is renamed into place so a crash never leaves a
/// half-written SOUL.md or MEMORY.md.
pub(crate) async fn write_home_file(
    home: &Path,
    file: BotHomeFile,
    content: &str,
) -> Result<(), String> {
    if content.len() > MAX_HOME_FILE_BYTES {
        return Err(format!(
            "{} is too large ({} bytes; the limit is {MAX_HOME_FILE_BYTES})",
            file_name(file),
            content.len()
        ));
    }
    let name = file_name(file);
    let path = home.join(name);
    let temporary = home.join(format!("{name}.tmp"));
    if let Err(err) = tokio::fs::write(&temporary, content).await {
        return Err(format!("failed to write {}: {err}", temporary.display()));
    }
    if let Err(err) = tokio::fs::rename(&temporary, &path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(format!("failed to replace {}: {err}", path.display()));
    }
    Ok(())
}

/// Whether `file_name` is a safe skill file: lowercase letters, digits and dashes plus `.md`.
/// The name becomes the file's last path component, so anything else could escape `skills/`.
pub(crate) fn is_valid_skill_file_name(file_name: &str) -> bool {
    let Some(stem) = file_name.strip_suffix(".md") else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    stem.chars().all(|character| {
        character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
    })
}

/// Writes one of the bot's skill files to `skills/<file_name>`, replacing what was there.
pub(crate) async fn write_skill(home: &Path, file_name: &str, body: &str) -> Result<(), String> {
    if !is_valid_skill_file_name(file_name) {
        return Err(format!(
            "invalid skill file name '{file_name}': use lowercase letters, digits, dashes and .md"
        ));
    }
    if body.len() > MAX_HOME_FILE_BYTES {
        return Err(format!(
            "{file_name} is too large ({} bytes; the limit is {MAX_HOME_FILE_BYTES})",
            body.len()
        ));
    }
    let folder = home.join("skills");
    if let Err(err) = tokio::fs::create_dir_all(&folder).await {
        return Err(format!(
            "failed to create skills folder {}: {err}",
            folder.display()
        ));
    }
    let path = folder.join(file_name);
    let temporary = folder.join(format!("{file_name}.tmp"));
    if let Err(err) = tokio::fs::write(&temporary, body).await {
        return Err(format!("failed to write {}: {err}", temporary.display()));
    }
    if let Err(err) = tokio::fs::rename(&temporary, &path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(format!("failed to replace {}: {err}", path.display()));
    }
    Ok(())
}

/// Lists every valid `.md` skill file under `skills/`, sorted alphabetically by file name.
pub(crate) async fn list_skills(home: &Path) -> Result<Vec<(String, String)>, String> {
    let folder = home.join("skills");
    let mut entries = match tokio::fs::read_dir(&folder).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(format!(
                "failed to read skills folder {}: {err}",
                folder.display()
            ));
        }
    };
    let mut names = Vec::new();
    loop {
        match entries.next_entry().await {
            Ok(Some(entry)) => {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                if is_valid_skill_file_name(&file_name) {
                    names.push(file_name);
                }
            }
            Ok(None) => break,
            Err(err) => {
                return Err(format!(
                    "failed to list skills folder {}: {err}",
                    folder.display()
                ));
            }
        }
    }
    names.sort();
    let mut skills = Vec::with_capacity(names.len());
    for name in names {
        let path = folder.join(&name);
        let content = match tokio::fs::read_to_string(&path).await {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => return Err(format!("failed to read {}: {err}", path.display())),
        };
        skills.push((name, content));
    }
    Ok(skills)
}

/// Removes one skill file from `skills/<file_name>`. Deleting a missing file is not an error.
pub(crate) async fn delete_skill(home: &Path, file_name: &str) -> Result<(), String> {
    if !is_valid_skill_file_name(file_name) {
        return Err(format!(
            "invalid skill file name '{file_name}': use lowercase letters, digits, dashes and .md"
        ));
    }
    let path = home.join("skills").join(file_name);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("failed to delete {}: {err}", path.display())),
    }
}

/// Adds one durable note to MEMORY.md as a `- ` line. Notes are single lines because a memory
/// file is a list the user can scan and edit.
pub(crate) async fn remember(home: &Path, note: &str) -> Result<(), String> {
    let note = note.trim();
    if note.is_empty() {
        return Err("a memory note cannot be empty".to_string());
    }
    if note.chars().count() > MAX_MEMORY_NOTE_CHARS {
        return Err(format!(
            "a memory note must be at most {MAX_MEMORY_NOTE_CHARS} characters"
        ));
    }
    if note.contains('\n') || note.contains('\r') {
        return Err("a memory note must be a single line".to_string());
    }
    let mut memory = match read_home_file(home, BotHomeFile::Memory).await {
        Ok(memory) => memory,
        Err(err) => return Err(err),
    };
    if !memory.is_empty() && !memory.ends_with('\n') {
        memory.push('\n');
    }
    memory.push_str("- ");
    memory.push_str(note);
    memory.push('\n');
    if memory.len() > MAX_HOME_FILE_BYTES {
        return Err(format!(
            "MEMORY.md would exceed the {MAX_HOME_FILE_BYTES}-byte limit; forget a note first"
        ));
    }
    write_home_file(home, BotHomeFile::Memory, &memory).await
}

/// Removes every `- ` line of MEMORY.md that contains `text`, returning how many it removed.
///
/// # Errors
/// An empty `text` is rejected: it would match every line.
pub(crate) async fn forget(home: &Path, text: &str) -> Result<usize, String> {
    if text.trim().is_empty() {
        return Err("say which memory text to forget".to_string());
    }
    let memory = match read_home_file(home, BotHomeFile::Memory).await {
        Ok(memory) => memory,
        Err(err) => return Err(err),
    };
    let mut kept = String::with_capacity(memory.len());
    let mut removed = 0;
    for line in memory.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        if body.starts_with("- ") && body.contains(text) {
            removed += 1;
            continue;
        }
        kept.push_str(line);
    }
    if removed > 0
        && let Err(err) = write_home_file(home, BotHomeFile::Memory, &kept).await
    {
        return Err(err);
    }
    Ok(removed)
}

/// Appends one `- ` line to `memory/journal/<date>.md`, creating the file and its folders when
/// needed. The date must be `YYYY-MM-DD` because it becomes a file name.
// Used by the bot journal MCP tool (a later task).
#[allow(dead_code)]
pub(crate) async fn append_journal(home: &Path, date: &str, line: &str) -> Result<(), String> {
    if !is_valid_date(date) {
        return Err(format!(
            "invalid journal date '{date}': expected YYYY-MM-DD"
        ));
    }
    let line = line.trim();
    if line.is_empty() {
        return Err("a journal line cannot be empty".to_string());
    }
    let folder = home.join("memory").join("journal");
    if let Err(err) = tokio::fs::create_dir_all(&folder).await {
        return Err(format!(
            "failed to create journal folder {}: {err}",
            folder.display()
        ));
    }
    let path = folder.join(format!("{date}.md"));
    let mut file = match tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .await
    {
        Ok(file) => file,
        Err(err) => return Err(format!("failed to open {}: {err}", path.display())),
    };
    if let Err(err) = file.write_all(format!("- {line}\n").as_bytes()).await {
        return Err(format!("failed to append to {}: {err}", path.display()));
    }
    // tokio's File finishes writes on a background thread; flush waits for the line to land
    // and reports a failed write instead of dropping it.
    if let Err(err) = file.flush().await {
        return Err(format!("failed to append to {}: {err}", path.display()));
    }
    Ok(())
}

/// Moves a bot's home folder to `bots/.deleted/<slug>-<epoch_ms>` when the bot is deleted.
/// A missing home is not an error, and user files are kept for the user to recover.
pub(crate) async fn retire_bot_home(data_dir: &Path, slug: &str) -> Result<(), String> {
    let home = match bot_home_path(data_dir, slug) {
        Ok(home) => home,
        Err(err) => return Err(err),
    };
    let deleted = bots_root(data_dir).join(".deleted");
    if let Err(err) = tokio::fs::create_dir_all(&deleted).await {
        return Err(format!(
            "failed to create retired bot folder {}: {err}",
            deleted.display()
        ));
    }
    let target = deleted.join(format!("{slug}-{}", now_epoch_ms()));
    match tokio::fs::rename(&home, &target).await {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "failed to retire bot home {}: {err}",
            home.display()
        )),
    }
}

/// The file on disk that backs a home file.
fn file_name(file: BotHomeFile) -> &'static str {
    match file {
        BotHomeFile::Soul => "SOUL.md",
        BotHomeFile::Memory => "MEMORY.md",
    }
}

/// Writes `content` only when the file does not exist yet.
async fn write_if_missing(home: &Path, file: BotHomeFile, content: &str) -> Result<(), String> {
    let path = home.join(file_name(file));
    match tokio::fs::try_exists(&path).await {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) => return Err(format!("failed to check {}: {err}", path.display())),
    }
    write_home_file(home, file, content).await
}

/// The starter SOUL.md for a new bot, so the user has a real file to edit from the start.
fn soul_seed(name: &str, purpose: &str) -> String {
    let purpose = purpose.trim();
    let purpose = if purpose.is_empty() {
        "Not set yet. Ask the owner in the first chat."
    } else {
        purpose
    };
    format!("# {name}\n\n## Purpose\n{purpose}\n\n## Rules\n\n## Style\n")
}

/// Whether `date` is exactly `NNNN-NN-NN`; the daemon does not validate the calendar, only the
/// shape it needs for a safe file name.
fn is_valid_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    if bytes.len() != 10 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 7) {
            if *byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_digit() {
            return false;
        }
    }
    true
}

/// Milliseconds since the Unix epoch, used to keep retired folders apart.
fn now_epoch_ms() -> u128 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_millis(),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_data_dir() -> tempfile::TempDir {
        match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create temp dir: {err}"),
        }
    }

    #[test]
    fn slug_validation_accepts_safe_names_and_rejects_path_escapes() {
        assert!(is_valid_slug("pr-reviewer"));
        assert!(is_valid_slug("bot2"));
        assert!(!is_valid_slug(""));
        assert!(!is_valid_slug("../x"));
        assert!(!is_valid_slug("A"));
        assert!(!is_valid_slug("-x"));
        assert!(!is_valid_slug("a/b"));
        assert!(!is_valid_slug(&"a".repeat(41)));
        assert!(is_valid_slug(&"a".repeat(40)));
    }

    #[tokio::test]
    async fn ensure_bot_home_creates_layout_and_keeps_an_edited_soul() {
        let dir = temp_data_dir();
        let home =
            match ensure_bot_home(dir.path(), "pr-reviewer", "PR Reviewer", "Review PRs").await {
                Ok(home) => home,
                Err(err) => panic!("ensure_bot_home failed: {err}"),
            };
        assert!(home.join("SOUL.md").is_file());
        assert!(home.join("MEMORY.md").is_file());
        assert!(home.join("memory").join("journal").is_dir());
        assert!(home.join("skills").is_dir());
        assert!(home.join("files").is_dir());

        let soul = match read_home_file(&home, BotHomeFile::Soul).await {
            Ok(soul) => soul,
            Err(err) => panic!("read SOUL.md failed: {err}"),
        };
        assert!(soul.starts_with("# PR Reviewer"));
        assert!(soul.contains("Review PRs"));

        if let Err(err) = write_home_file(&home, BotHomeFile::Soul, "# Edited\n").await {
            panic!("write SOUL.md failed: {err}");
        }
        if let Err(err) = ensure_bot_home(dir.path(), "pr-reviewer", "PR Reviewer", "Other").await {
            panic!("second ensure_bot_home failed: {err}");
        }
        let soul = match read_home_file(&home, BotHomeFile::Soul).await {
            Ok(soul) => soul,
            Err(err) => panic!("read SOUL.md failed: {err}"),
        };
        assert_eq!(soul, "# Edited\n");
    }

    #[tokio::test]
    async fn home_files_round_trip_and_respect_the_size_cap() {
        let dir = temp_data_dir();
        let home = match ensure_bot_home(dir.path(), "notes", "Notes", "").await {
            Ok(home) => home,
            Err(err) => panic!("ensure_bot_home failed: {err}"),
        };
        let soul = match read_home_file(&home, BotHomeFile::Soul).await {
            Ok(soul) => soul,
            Err(err) => panic!("read SOUL.md failed: {err}"),
        };
        assert!(soul.contains("Not set yet. Ask the owner in the first chat."));

        let content = "# Kept\n".to_string() + &"x".repeat(MAX_HOME_FILE_BYTES - 8);
        if let Err(err) = write_home_file(&home, BotHomeFile::Soul, &content).await {
            panic!("write at the cap failed: {err}");
        }
        let read_back = match read_home_file(&home, BotHomeFile::Soul).await {
            Ok(read_back) => read_back,
            Err(err) => panic!("read SOUL.md failed: {err}"),
        };
        assert_eq!(read_back, content);

        let too_large = "x".repeat(MAX_HOME_FILE_BYTES + 1);
        match write_home_file(&home, BotHomeFile::Soul, &too_large).await {
            Ok(()) => panic!("write past the cap should fail"),
            Err(err) => assert!(err.contains("too large")),
        }
    }

    #[tokio::test]
    async fn remember_appends_lines_and_forget_removes_matching_lines() {
        let dir = temp_data_dir();
        let home = match ensure_bot_home(dir.path(), "memory", "Memory", "").await {
            Ok(home) => home,
            Err(err) => panic!("ensure_bot_home failed: {err}"),
        };
        if let Err(err) = remember(&home, "likes tabs").await {
            panic!("remember failed: {err}");
        }
        if let Err(err) = remember(&home, "prefers small PRs").await {
            panic!("remember failed: {err}");
        }
        match remember(&home, "   ").await {
            Ok(()) => panic!("an empty note should be rejected"),
            Err(err) => assert!(err.contains("empty")),
        }
        match remember(&home, "two\nlines").await {
            Ok(()) => panic!("a multi-line note should be rejected"),
            Err(err) => assert!(err.contains("single line")),
        }
        let memory = match read_home_file(&home, BotHomeFile::Memory).await {
            Ok(memory) => memory,
            Err(err) => panic!("read MEMORY.md failed: {err}"),
        };
        assert!(memory.contains("- likes tabs"));
        assert!(memory.contains("- prefers small PRs"));

        let removed = match forget(&home, "tabs").await {
            Ok(removed) => removed,
            Err(err) => panic!("forget failed: {err}"),
        };
        assert_eq!(removed, 1);
        let memory = match read_home_file(&home, BotHomeFile::Memory).await {
            Ok(memory) => memory,
            Err(err) => panic!("read MEMORY.md failed: {err}"),
        };
        assert!(!memory.contains("likes tabs"));
        assert!(memory.contains("- prefers small PRs"));

        let removed = match forget(&home, "nothing matches").await {
            Ok(removed) => removed,
            Err(err) => panic!("forget failed: {err}"),
        };
        assert_eq!(removed, 0);
        match forget(&home, "").await {
            Ok(_) => panic!("forgetting empty text should be rejected"),
            Err(err) => assert!(err.contains("forget")),
        }
    }

    #[tokio::test]
    async fn journal_appends_one_line_per_call_and_rejects_bad_dates() {
        let dir = temp_data_dir();
        let home = match ensure_bot_home(dir.path(), "journal", "Journal", "").await {
            Ok(home) => home,
            Err(err) => panic!("ensure_bot_home failed: {err}"),
        };
        if let Err(err) = append_journal(&home, "2026-12-05", "fixed the flaky test").await {
            panic!("append_journal failed: {err}");
        }
        if let Err(err) = append_journal(&home, "2026-12-05", "reviewed a PR").await {
            panic!("append_journal failed: {err}");
        }
        let path = home.join("memory").join("journal").join("2026-12-05.md");
        let journal = match tokio::fs::read_to_string(&path).await {
            Ok(journal) => journal,
            Err(err) => panic!("failed to read the journal: {err}"),
        };
        assert_eq!(journal, "- fixed the flaky test\n- reviewed a PR\n");
        match append_journal(&home, "2026-12-5", "short date").await {
            Ok(()) => panic!("a malformed date should be rejected"),
            Err(err) => assert!(err.contains("YYYY-MM-DD")),
        }
    }

    #[tokio::test]
    async fn retire_bot_home_moves_the_folder_and_tolerates_a_missing_one() {
        let dir = temp_data_dir();
        let home = match ensure_bot_home(dir.path(), "retired", "Retired", "").await {
            Ok(home) => home,
            Err(err) => panic!("ensure_bot_home failed: {err}"),
        };
        if let Err(err) = tokio::fs::write(home.join("files").join("report.txt"), "kept").await {
            panic!("failed to seed a user file: {err}");
        }
        if let Err(err) = retire_bot_home(dir.path(), "retired").await {
            panic!("retire_bot_home failed: {err}");
        }
        assert!(!home.exists());
        let deleted = bots_root(dir.path()).join(".deleted");
        let entries = match std::fs::read_dir(&deleted) {
            Ok(entries) => entries,
            Err(err) => panic!("failed to list retired folders: {err}"),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => panic!("failed to read a retired folder: {err}"),
            };
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        assert_eq!(names.len(), 1);
        let name = match names.first() {
            Some(name) => name,
            None => panic!("expected one retired bot folder"),
        };
        assert!(name.starts_with("retired-"));

        if let Err(err) = retire_bot_home(dir.path(), "retired").await {
            panic!("retiring a missing home should succeed: {err}");
        }
        match retire_bot_home(dir.path(), "../escape").await {
            Ok(()) => panic!("a bad slug should be rejected"),
            Err(err) => assert!(err.contains("invalid bot slug")),
        }
    }

    #[tokio::test]
    async fn skills_list_write_and_delete_round_trip() {
        let dir = temp_data_dir();
        let home = match ensure_bot_home(dir.path(), "skilled", "Skilled", "").await {
            Ok(home) => home,
            Err(err) => panic!("ensure_bot_home failed: {err}"),
        };
        if let Err(err) = write_skill(&home, "b-check.md", "# B\n").await {
            panic!("write_skill b failed: {err}");
        }
        if let Err(err) = write_skill(&home, "a-check.md", "# A\n").await {
            panic!("write_skill a failed: {err}");
        }
        let skills = match list_skills(&home).await {
            Ok(skills) => skills,
            Err(err) => panic!("list_skills failed: {err}"),
        };
        assert_eq!(
            skills,
            vec![
                ("a-check.md".to_string(), "# A\n".to_string()),
                ("b-check.md".to_string(), "# B\n".to_string()),
            ]
        );
        if let Err(err) = delete_skill(&home, "a-check.md").await {
            panic!("delete_skill failed: {err}");
        }
        let remaining = match list_skills(&home).await {
            Ok(skills) => skills,
            Err(err) => panic!("list_skills after delete failed: {err}"),
        };
        assert_eq!(
            remaining,
            vec![("b-check.md".to_string(), "# B\n".to_string())]
        );
        match write_skill(&home, "../bad.md", "nope").await {
            Ok(()) => panic!("invalid skill file name should be rejected"),
            Err(err) => assert!(err.contains("invalid skill file name")),
        }
    }
}
