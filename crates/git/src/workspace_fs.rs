//! Confined workspace filesystem access and respect-gitignore search built on
//! `dunce`, `cap_std`, `ignore`, and `regex`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use ignore::WalkBuilder;
use regex::RegexBuilder;
use uuid::Uuid;

use crate::GitError;
use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};

pub const MAX_READ_FILE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ASSET_FILE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_LIST_ENTRIES: usize = 2_000;
pub const MAX_IGNORED_FILES: usize = 500;
pub const MAX_SEARCH_ENTRIES_LIMIT: usize = 200;
pub const MAX_SEARCH_CONTENTS_LIMIT: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEntryItem {
    pub path: String,
    pub kind: String,
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceReadResult {
    pub relative_path: String,
    pub contents: String,
    pub byte_length: u64,
    pub truncated: bool,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentMatchRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceContentMatch {
    pub path: String,
    pub line_number: u32,
    pub line_content: String,
    pub match_ranges: Vec<ContentMatchRange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceSearchContentsOutput {
    pub matches: Vec<WorkspaceContentMatch>,
    pub truncated: bool,
    pub regex_fallback_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceIgnoredFileItem {
    pub path: String,
    pub byte_length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPathMetadata {
    pub kind: String,
    pub byte_length: Option<u64>,
    pub mime_type: Option<String>,
}

fn canonical_root(cwd: &str) -> Result<PathBuf, GitError> {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
        return Err(GitError::InvalidInput("cwd must not be empty".to_string()));
    }
    let expanded = expand_tilde(trimmed);
    let canonical = match dunce::canonicalize(&expanded) {
        Ok(p) => p,
        Err(err) => {
            return Err(GitError::NotFound(format!(
                "workspace root '{}': {err}",
                expanded.display()
            )));
        }
    };
    let meta = match fs::metadata(&canonical) {
        Ok(m) => m,
        Err(err) => {
            return Err(GitError::Io(format!(
                "stat '{}': {err}",
                canonical.display()
            )));
        }
    };
    if !meta.is_dir() {
        return Err(GitError::InvalidInput(format!(
            "workspace root '{}' is not a directory",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// `HOME`, or `USERPROFILE` on Windows where `HOME` is normally unset.
fn home_dir_os() -> Option<std::ffi::OsString> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(home) = home_dir_os()
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = home_dir_os()
    {
        return PathBuf::from(home).join(rest);
    }
    #[cfg(windows)]
    if let Some(rest) = raw.strip_prefix("~\\")
        && let Some(home) = home_dir_os()
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

/// Validates and normalizes a workspace-relative path, rejecting `..`, leading slashes,
/// Windows prefixes, NUL bytes, and `.git` internal mutations when `block_dot_git` is set.
fn normalize_relative_path(raw: &str, block_dot_git: bool) -> Result<PathBuf, GitError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(GitError::InvalidInput(
            "relative path must not be empty".to_string(),
        ));
    }
    let candidate = Path::new(trimmed);
    let mut normalized = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => {
                if block_dot_git && normalized.as_os_str().is_empty() && part == ".git" {
                    return Err(GitError::OutsideRoot(
                        "writing inside .git is forbidden".to_string(),
                    ));
                }
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(GitError::OutsideRoot(format!(
                    "path '{trimmed}' escapes workspace root"
                )));
            }
        }
    }
    if normalized.as_os_str().is_empty() {
        return Err(GitError::InvalidInput(
            "relative path resolved to workspace root".to_string(),
        ));
    }
    Ok(normalized)
}

/// Accepts either a workspace-relative path OR an absolute path strictly inside `root`.
fn resolve_readable_relpath(root: &Path, input_path: &str) -> Result<PathBuf, GitError> {
    let trimmed = input_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(GitError::InvalidInput("path must not be empty".to_string()));
    }
    let expanded = expand_tilde(trimmed);
    if expanded.is_absolute() {
        let canonical_target = match dunce::canonicalize(&expanded) {
            Ok(p) => p,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // If absent, check stripped lexical containment before reporting NotFound cleanly.
                let stripped = match expanded.strip_prefix(root) {
                    Ok(s) => s,
                    Err(_) => {
                        return Err(GitError::OutsideRoot(format!(
                            "path '{trimmed}' is outside '{}'",
                            root.display()
                        )));
                    }
                };
                return normalize_relative_path(&stripped.to_string_lossy(), false);
            }
            Err(err) => {
                return Err(GitError::Io(format!(
                    "canonicalize '{}': {err}",
                    expanded.display()
                )));
            }
        };
        let rel = match canonical_target.strip_prefix(root) {
            Ok(s) => s,
            Err(_) => {
                return Err(GitError::OutsideRoot(format!(
                    "path '{}' is outside workspace root",
                    canonical_target.display()
                )));
            }
        };
        return normalize_relative_path(&rel.to_string_lossy(), false);
    }
    normalize_relative_path(trimmed, false)
}

fn path_to_slash_string(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn is_image_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" | "ico" | "bmp"
    )
}

pub fn guess_mime_type(path: &Path) -> Option<String> {
    let Some(ext_os) = path.extension().and_then(|e| e.to_str()) else {
        return None;
    };
    let ext = ext_os.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "html" | "htm" => "text/html; charset=utf-8",
        "json" => "application/json",
        "md" | "txt" | "rs" | "ts" | "tsx" | "js" | "jsx" | "css" | "toml" | "yaml" | "yml" => {
            "text/plain; charset=utf-8"
        }
        _ => return None,
    };
    Some(mime.to_string())
}

fn byte_offset_to_utf16(line: &str, byte_idx: usize) -> u32 {
    let clamped = byte_idx.min(line.len());
    let slice = match line.get(..clamped) {
        Some(s) => s,
        None => "",
    };
    let units = slice.encode_utf16().count();
    match u32::try_from(units) {
        Ok(n) => n,
        Err(_) => u32::MAX,
    }
}

/// Lists immediate entries inside `cwd` or optional `directory_path` using `cap_std`.
pub fn list_entries(
    cwd: &str,
    directory_path: Option<&str>,
) -> Result<(Vec<WorkspaceEntryItem>, bool), GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let root_dir = match Dir::open_ambient_dir(&root, ambient_authority()) {
        Ok(d) => d,
        Err(err) => return Err(GitError::Io(format!("open root dir: {err}"))),
    };

    let rel_dir = match directory_path.map(str::trim) {
        Some(raw) if !raw.is_empty() && raw != "." => {
            let rel = match resolve_readable_relpath(&root, raw) {
                Ok(p) => p,
                Err(err) => return Err(err),
            };
            Some(rel)
        }
        _ => None,
    };

    let target_dir = match rel_dir {
        Some(ref rel) => match root_dir.open_dir(rel) {
            Ok(d) => d,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(GitError::NotFound(format!("directory '{}'", rel.display())));
            }
            Err(err) => return Err(GitError::Io(format!("open dir '{}': {err}", rel.display()))),
        },
        None => match root_dir.open_dir(".") {
            Ok(d) => d,
            Err(err) => return Err(GitError::Io(format!("open root dir: {err}"))),
        },
    };

    let gitignore_path = root.join(".gitignore");
    let gitignore = if gitignore_path.is_file() {
        let mut builder = ignore::gitignore::GitignoreBuilder::new(&root);
        let _ = builder.add(&gitignore_path);
        builder.build().ok()
    } else {
        None
    };

    let read_iter = match target_dir.entries() {
        Ok(iter) => iter,
        Err(err) => return Err(GitError::Io(format!("read dir entries: {err}"))),
    };

    let mut entries = Vec::new();
    let mut truncated = false;
    for entry_res in read_iter {
        let Ok(entry) = entry_res else {
            continue;
        };
        let file_name = entry.file_name();
        let name_lossy = file_name.to_string_lossy();
        if name_lossy == ".git" || name_lossy.is_empty() {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let kind = if file_type.is_dir() {
            "directory"
        } else if file_type.is_file() {
            "file"
        } else {
            // Confirm symlink targets remain inside `root` before exposing them.
            let rel_candidate = match rel_dir {
                Some(ref prefix) => prefix.join(&file_name),
                None => PathBuf::from(&file_name),
            };
            let full_candidate = root.join(&rel_candidate);
            let Ok(canon) = dunce::canonicalize(&full_candidate) else {
                continue;
            };
            if !canon.starts_with(&root) {
                continue;
            }
            if canon.is_dir() { "directory" } else { "file" }
        };

        let rel_path = match rel_dir {
            Some(ref prefix) => prefix.join(&file_name),
            None => PathBuf::from(&file_name),
        };
        let rel_slash = path_to_slash_string(&rel_path);
        let ignored = match gitignore {
            Some(ref gi) => gi
                .matched_path_or_any_parents(root.join(&rel_path), kind == "directory")
                .is_ignore(),
            None => false,
        };
        entries.push(WorkspaceEntryItem {
            path: rel_slash,
            kind: kind.to_string(),
            ignored,
        });
        if entries.len() >= MAX_LIST_ENTRIES {
            truncated = true;
            break;
        }
    }

    entries.sort_by(|a, b| {
        let a_dir = a.kind == "directory";
        let b_dir = b.kind == "directory";
        match (a_dir, b_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.path.to_lowercase().cmp(&b.path.to_lowercase()),
        }
    });

    Ok((entries, truncated))
}

/// Confined file read capped at `MAX_READ_FILE_BYTES`, rejecting symlinks outside `cwd` and binary files.
pub fn read_file(
    cwd: &str,
    requested_path: &str,
    allow_missing: bool,
) -> Result<WorkspaceReadResult, GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let rel = match resolve_readable_relpath(&root, requested_path) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let rel_slash = path_to_slash_string(&rel);

    let root_dir = match Dir::open_ambient_dir(&root, ambient_authority()) {
        Ok(d) => d,
        Err(err) => return Err(GitError::Io(format!("open root dir: {err}"))),
    };

    let meta = match root_dir.symlink_metadata(&rel) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && allow_missing => {
            return Ok(WorkspaceReadResult {
                relative_path: rel_slash,
                contents: String::new(),
                byte_length: 0,
                truncated: false,
                exists: false,
            });
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(GitError::NotFound(format!("file '{rel_slash}'")));
        }
        Err(err) => return Err(GitError::Io(format!("stat '{rel_slash}': {err}"))),
    };

    if meta.is_symlink() {
        let Ok(canon) = dunce::canonicalize(root.join(&rel)) else {
            return Err(GitError::OutsideRoot(format!(
                "symlink target for '{rel_slash}' cannot be resolved inside root"
            )));
        };
        if !canon.starts_with(&root) {
            return Err(GitError::OutsideRoot(format!(
                "symlink '{rel_slash}' points outside workspace root"
            )));
        }
    }

    let file = match root_dir.open(&rel) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound && allow_missing => {
            return Ok(WorkspaceReadResult {
                relative_path: rel_slash,
                contents: String::new(),
                byte_length: 0,
                truncated: false,
                exists: false,
            });
        }
        Err(err) => return Err(GitError::Io(format!("open '{rel_slash}': {err}"))),
    };
    let file_meta = match file.metadata() {
        Ok(m) => m,
        Err(err) => return Err(GitError::Io(format!("metadata '{rel_slash}': {err}"))),
    };
    if !file_meta.is_file() {
        return Err(GitError::InvalidInput(format!(
            "'{rel_slash}' is not a regular file"
        )));
    }
    let total_bytes = file_meta.len();
    let max_read_u64 = match u64::try_from(MAX_READ_FILE_BYTES) {
        Ok(n) => n,
        Err(_) => u64::MAX,
    };
    let mut buf = Vec::new();
    let mut limited = file.take(max_read_u64.saturating_add(1));
    if let Err(err) = limited.read_to_end(&mut buf) {
        return Err(GitError::Io(format!("read '{rel_slash}': {err}")));
    }

    let truncated = buf.len() > MAX_READ_FILE_BYTES;
    if truncated {
        buf.truncate(MAX_READ_FILE_BYTES);
    }
    if buf.contains(&0) {
        return Err(GitError::BinaryFile(rel_slash));
    }
    let contents = String::from_utf8_lossy(&buf).into_owned();
    Ok(WorkspaceReadResult {
        relative_path: rel_slash,
        contents,
        byte_length: total_bytes,
        truncated,
        exists: true,
    })
}

/// Reads arbitrary asset bytes safely inside `cwd` (capped at 50 MiB, allowing binary files).
pub fn read_asset_file_bytes(
    cwd: &str,
    requested_path: &str,
) -> Result<(PathBuf, Vec<u8>, String), GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let rel = match resolve_readable_relpath(&root, requested_path) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let root_dir = match Dir::open_ambient_dir(&root, ambient_authority()) {
        Ok(d) => d,
        Err(err) => return Err(GitError::Io(format!("open root dir: {err}"))),
    };
    let file = match root_dir.open(&rel) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(GitError::NotFound(format!("asset '{}'", rel.display())));
        }
        Err(err) => {
            return Err(GitError::Io(format!(
                "open asset '{}': {err}",
                rel.display()
            )));
        }
    };
    let meta = match file.metadata() {
        Ok(m) => m,
        Err(err) => return Err(GitError::Io(format!("stat asset: {err}"))),
    };
    if !meta.is_file() {
        return Err(GitError::InvalidInput("asset is not a file".to_string()));
    }
    let max_u64 = match u64::try_from(MAX_ASSET_FILE_BYTES) {
        Ok(n) => n,
        Err(_) => u64::MAX,
    };
    if meta.len() > max_u64 {
        return Err(GitError::InvalidInput(
            "asset exceeds 50 MiB limit".to_string(),
        ));
    }
    let mut bytes = Vec::new();
    let mut limited = file.take(max_u64.saturating_add(1));
    if let Err(err) = limited.read_to_end(&mut bytes) {
        return Err(GitError::Io(format!("read asset: {err}")));
    }
    if bytes.len() > MAX_ASSET_FILE_BYTES {
        return Err(GitError::InvalidInput(
            "asset exceeds 50 MiB limit".to_string(),
        ));
    }
    let mime = match guess_mime_type(&rel) {
        Some(m) => m,
        None => "application/octet-stream".to_string(),
    };
    Ok((root.join(&rel), bytes, mime))
}

/// Confined atomic file write for strictly workspace-relative paths inside `cwd`.
pub fn write_file(cwd: &str, relative_path: &str, contents: &str) -> Result<String, GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let rel = match normalize_relative_path(relative_path, true) {
        Ok(p) => p,
        Err(err) => return Err(err),
    };
    let root_dir = match Dir::open_ambient_dir(&root, ambient_authority()) {
        Ok(d) => d,
        Err(err) => return Err(GitError::Io(format!("open root dir: {err}"))),
    };

    if let Some(parent) = rel.parent()
        && !parent.as_os_str().is_empty()
        && let Err(err) = root_dir.create_dir_all(parent)
    {
        return Err(GitError::Io(format!(
            "create parent directory '{}': {err}",
            parent.display()
        )));
    }

    let tmp_name = format!(".kingscode-tmp-{}", Uuid::new_v4());
    let tmp_rel = match rel.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(&tmp_name),
        _ => PathBuf::from(&tmp_name),
    };

    let mut tmp_file = match root_dir.create(&tmp_rel) {
        Ok(f) => f,
        Err(err) => {
            return Err(GitError::Io(format!(
                "create temp write file '{}': {err}",
                tmp_rel.display()
            )));
        }
    };
    if let Err(err) = tmp_file.write_all(contents.as_bytes()) {
        drop(tmp_file);
        let _ = root_dir.remove_file(&tmp_rel);
        return Err(GitError::Io(format!("write file contents: {err}")));
    }
    if let Err(err) = tmp_file.sync_all() {
        drop(tmp_file);
        let _ = root_dir.remove_file(&tmp_rel);
        return Err(GitError::Io(format!("sync temp file: {err}")));
    }
    drop(tmp_file);

    if let Err(err) = root_dir.rename(&tmp_rel, &root_dir, &rel) {
        let _ = root_dir.remove_file(&tmp_rel);
        return Err(GitError::Io(format!(
            "rename temp file to '{}': {err}",
            rel.display()
        )));
    }
    Ok(path_to_slash_string(&rel))
}

/// Searches workspace entry paths respecting `.gitignore`.
pub fn search_entries(
    cwd: &str,
    query: &str,
    limit: usize,
    kind_filter: Option<&str>,
    image_only: bool,
) -> Result<(Vec<WorkspaceEntryItem>, bool), GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let capped_limit = limit.clamp(1, MAX_SEARCH_ENTRIES_LIMIT);
    let query_lower = query.trim().to_ascii_lowercase();

    let mut walker = WalkBuilder::new(&root);
    walker
        .hidden(false)
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != ".git");

    let mut matches = Vec::new();
    let mut truncated = false;
    for result in walker.build() {
        let Ok(dent) = result else {
            continue;
        };
        let path = dent.path();
        if path == root {
            continue;
        }
        let Ok(rel) = path.strip_prefix(&root) else {
            continue;
        };
        let is_dir = match dent.file_type() {
            Some(ft) => ft.is_dir(),
            None => continue,
        };
        let kind = if is_dir { "directory" } else { "file" };
        if let Some(expected_kind) = kind_filter
            && expected_kind != kind
        {
            continue;
        }
        if image_only && (is_dir || !is_image_extension(rel)) {
            continue;
        }
        let rel_slash = path_to_slash_string(rel);
        if !query_lower.is_empty() && !rel_slash.to_ascii_lowercase().contains(&query_lower) {
            continue;
        }
        if matches.len() >= capped_limit {
            truncated = true;
            break;
        }
        matches.push(WorkspaceEntryItem {
            path: rel_slash,
            kind: kind.to_string(),
            ignored: false,
        });
    }

    Ok((matches, truncated))
}

/// Searches workspace file contents respecting `.gitignore`, with UTF-16 match ranges
/// and literal fallback on invalid regex syntax.
pub fn search_contents(
    cwd: &str,
    query: &str,
    limit: usize,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
) -> Result<WorkspaceSearchContentsOutput, GitError> {
    if query.is_empty() {
        return Err(GitError::InvalidInput(
            "query must not be empty".to_string(),
        ));
    }
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let capped_limit = limit.clamp(1, MAX_SEARCH_CONTENTS_LIMIT);

    let mut regex_fallback_error: Option<String> = None;
    let raw_pattern = if use_regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let full_pattern = if whole_word {
        format!(r"\b(?:{raw_pattern})\b")
    } else {
        raw_pattern
    };

    // A literal search matches a line exactly when it matches somewhere in the file, so one
    // whole-file check can skip files without a match. Regex searches still scan every line:
    // anchors such as `^` or `\A` mean something different on the whole file.
    let mut whole_file_check_is_exact = !use_regex;
    let compiled_regex = match RegexBuilder::new(&full_pattern)
        .case_insensitive(!case_sensitive)
        .build()
    {
        Ok(re) => re,
        Err(err) => {
            whole_file_check_is_exact = true;
            regex_fallback_error = Some(err.to_string());
            let escaped = regex::escape(query);
            let fallback_pattern = if whole_word {
                format!(r"\b(?:{escaped})\b")
            } else {
                escaped
            };
            match RegexBuilder::new(&fallback_pattern)
                .case_insensitive(!case_sensitive)
                .build()
            {
                Ok(re) => re,
                Err(fallback_err) => {
                    return Err(GitError::InvalidInput(format!(
                        "search pattern error: {fallback_err}"
                    )));
                }
            }
        }
    };

    let mut walker = WalkBuilder::new(&root);
    walker
        .hidden(false)
        .follow_links(false)
        .filter_entry(|entry| entry.file_name() != ".git");

    let mut matches = Vec::new();
    let mut truncated = false;

    for result in walker.build() {
        let Ok(dent) = result else {
            continue;
        };
        let Some(ft) = dent.file_type() else {
            continue;
        };
        if !ft.is_file() {
            continue;
        }
        let path = dent.path();
        let Ok(rel) = path.strip_prefix(&root) else {
            continue;
        };
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        let max_u64 = match u64::try_from(MAX_READ_FILE_BYTES) {
            Ok(n) => n,
            Err(_) => u64::MAX,
        };
        if meta.len() > max_u64 {
            continue;
        }
        let Ok(bytes) = fs::read(path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        if whole_file_check_is_exact && !compiled_regex.is_match(text) {
            continue;
        }
        let rel_slash = path_to_slash_string(rel);
        for (line_idx, line) in text.lines().enumerate() {
            let mut ranges = Vec::new();
            for mat in compiled_regex.find_iter(line) {
                ranges.push(ContentMatchRange {
                    start: byte_offset_to_utf16(line, mat.start()),
                    end: byte_offset_to_utf16(line, mat.end()),
                });
            }
            if ranges.is_empty() {
                continue;
            }
            if matches.len() >= capped_limit {
                truncated = true;
                return Ok(WorkspaceSearchContentsOutput {
                    matches,
                    truncated,
                    regex_fallback_error,
                });
            }
            let line_number = match u32::try_from(line_idx.saturating_add(1)) {
                Ok(n) => n,
                Err(_) => u32::MAX,
            };
            matches.push(WorkspaceContentMatch {
                path: rel_slash.clone(),
                line_number,
                line_content: line.to_string(),
                match_ranges: ranges,
            });
        }
    }

    Ok(WorkspaceSearchContentsOutput {
        matches,
        truncated,
        regex_fallback_error,
    })
}

/// Lists untracked git-ignored files inside a repository without descending into ignored directories.
pub async fn list_ignored_files(
    runner: &GitRunner,
    cwd: &str,
    base_env: &BTreeMap<String, String>,
    query: Option<&str>,
) -> Result<(Vec<WorkspaceIgnoredFileItem>, bool), GitError> {
    let root = match canonical_root(cwd) {
        Ok(r) => r,
        Err(err) => return Err(err),
    };
    let out = match runner
        .run(
            &root,
            base_env,
            &[
                "ls-files",
                "-z",
                "--others",
                "--ignored",
                "--exclude-standard",
                "--directory",
            ],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
    {
        Ok(o) => o,
        Err(err) => return Err(err),
    };
    if !out.success {
        return Ok((Vec::new(), false));
    }

    let query_lower = match query {
        Some(q) => q.trim().to_ascii_lowercase(),
        None => String::new(),
    };
    let mut items = Vec::new();
    let mut truncated = false;
    for slice in out.stdout.split(|b| *b == 0) {
        if slice.is_empty() {
            continue;
        }
        let rel = String::from_utf8_lossy(slice).into_owned();
        if rel.ends_with('/') {
            continue;
        }
        if !query_lower.is_empty() && !rel.to_ascii_lowercase().contains(&query_lower) {
            continue;
        }
        let full = root.join(&rel);
        let Ok(meta) = fs::symlink_metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if items.len() >= MAX_IGNORED_FILES {
            truncated = true;
            break;
        }
        items.push(WorkspaceIgnoredFileItem {
            path: rel,
            byte_length: meta.len(),
        });
    }
    Ok((items, truncated))
}

/// Returns file/directory/other metadata for a batch of up to 64 host paths.
pub fn get_metadata(paths: &[String]) -> Result<Vec<Option<HostPathMetadata>>, GitError> {
    if paths.is_empty() || paths.len() > 64 {
        return Err(GitError::InvalidInput(
            "metadata paths count must be 1..=64".to_string(),
        ));
    }
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let expanded = expand_tilde(raw.trim());
        if !expanded.is_absolute() {
            out.push(None);
            continue;
        }
        let Ok(meta) = fs::metadata(&expanded) else {
            out.push(None);
            continue;
        };
        if meta.is_dir() {
            out.push(Some(HostPathMetadata {
                kind: "directory".to_string(),
                byte_length: None,
                mime_type: None,
            }));
        } else if meta.is_file() {
            out.push(Some(HostPathMetadata {
                kind: "file".to_string(),
                byte_length: Some(meta.len()),
                mime_type: guess_mime_type(&expanded),
            }));
        } else {
            out.push(Some(HostPathMetadata {
                kind: "other".to_string(),
                byte_length: None,
                mime_type: None,
            }));
        }
    }
    Ok(out)
}
