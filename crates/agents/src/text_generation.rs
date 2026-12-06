//! Commit messages written by a provider: the prompt sent, the reply schema, and
//! reading the `{subject, body}` object a provider returns.

use serde_json::{Value, json};

/// Git tooling wraps subjects past this; longer generated subjects are cut here.
const MAX_SUBJECT_CHARS: usize = 72;
const MAX_STAGED_SUMMARY_CHARS: usize = 6_000;
const MAX_STAGED_PATCH_CHARS: usize = 40_000;
const FALLBACK_SUBJECT: &str = "Update project files";
const MAX_STYLE_INSTRUCTIONS_CHARS: usize = 20_000;
const MAX_THREAD_TITLE_CHARS: usize = 60;
const MAX_THREAD_TITLE_USER_MESSAGE_CHARS: usize = 4_000;
const MAX_THREAD_TITLE_ASSISTANT_REPLY_CHARS: usize = 4_000;
const MAX_PROMPT_SUGGESTION_CHARS: usize = 140;
const MAX_PROMPT_SUGGESTION_CONTEXT_CHARS: usize = 4_000;

/// Instructions for the Conventional Commits writing style.
const CONVENTIONAL_COMMITS_INSTRUCTIONS: &str = "Use Conventional Commits when generating commit subjects. Prefer the narrowest accurate type and include a scope only when it is obvious from the diff. Start the description after the colon with a lowercase word, never a proper noun or acronym, because commitlint rejects a capitalized description.";
/// Instructions for the repository conventions writing style (the default).
const REPO_CONVENTIONS_INSTRUCTIONS: &str =
    "Follow the repository's established commit message style when examples are available.";

/// How a generated commit message is styled, from the Source Control writing style setting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitStyle {
    /// Added to the prompt under "Additional instructions"; none when empty.
    pub instructions: String,
    /// Lowercases a capitalized description after the `type(scope):` prefix, as commitlint wants.
    pub conventional_commits: bool,
}

impl CommitStyle {
    /// The Conventional Commits style.
    pub fn conventional_commits() -> Self {
        Self {
            instructions: CONVENTIONAL_COMMITS_INSTRUCTIONS.to_string(),
            conventional_commits: true,
        }
    }

    /// The user's own instructions; an empty string adds none.
    pub fn custom(instructions: &str) -> Self {
        Self {
            instructions: instructions.trim().to_string(),
            conventional_commits: false,
        }
    }

    /// Follow the repository: the base instruction plus whichever examples exist, namely recent
    /// commit subjects and the repository's `AGENTS.md` and `CLAUDE.md` (pass empty strings for
    /// any that are missing or do not apply).
    pub fn repo_conventions(recent_subjects: &[String], agents_md: &str, claude_md: &str) -> Self {
        let mut examples: Vec<String> = Vec::new();
        if !recent_subjects.is_empty() {
            examples.push(format!(
                "Recent commit subjects from this repository:\n{}",
                recent_subjects.join("\n")
            ));
        }
        if !agents_md.is_empty() {
            examples.push(format!("Local AGENTS.md:\n{agents_md}"));
        }
        if !claude_md.is_empty() && claude_md != agents_md {
            examples.push(format!("Local CLAUDE.md:\n{claude_md}"));
        }
        let instructions = if examples.is_empty() {
            REPO_CONVENTIONS_INSTRUCTIONS.to_string()
        } else {
            format!(
                "{REPO_CONVENTIONS_INSTRUCTIONS}\n\n{}",
                examples.join("\n\n")
            )
        };
        Self {
            instructions,
            conventional_commits: false,
        }
    }
}

/// A generated commit message, already cleaned up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMessage {
    /// One imperative line, at most 72 characters, no trailing period.
    pub subject: String,
    /// Optional detail; empty when the provider gave none.
    pub body: String,
}

impl CommitMessage {
    /// The message `git commit -m` takes: the subject, then a blank line and the body if any.
    pub fn to_git_message(&self) -> String {
        if self.body.is_empty() {
            self.subject.clone()
        } else {
            format!("{}\n\n{}", self.subject, self.body)
        }
    }
}

/// The prompt asking for a commit message for the staged changes. Long inputs are cut, so the
/// prompt stays within what a quick model call can take.
pub fn commit_message_prompt(
    branch: Option<&str>,
    staged_summary: &str,
    staged_patch: &str,
    style: &CommitStyle,
) -> String {
    let branch_label = match branch {
        Some(branch) => branch,
        None => "(detached)",
    };
    let mut lines: Vec<String> = [
        "You write concise git commit messages.",
        "Return a JSON object with keys: subject, body.",
        "Rules:",
        "- subject must be imperative, <= 72 chars, and no trailing period",
        "- body can be empty string or short bullet points",
        "- capture the primary user-visible or developer-visible change",
    ]
    .iter()
    .map(|line| (*line).to_string())
    .collect();
    let instructions = style.instructions.trim();
    if !instructions.is_empty() {
        lines.push(String::new());
        lines.push("Additional instructions:".to_string());
        lines.push(limit_section(instructions, MAX_STYLE_INSTRUCTIONS_CHARS));
    }
    lines.extend([
        String::new(),
        format!("Branch: {branch_label}"),
        String::new(),
        "Staged files:".to_string(),
        limit_section(staged_summary, MAX_STAGED_SUMMARY_CHARS),
        String::new(),
        "Staged patch:".to_string(),
        limit_section(staged_patch, MAX_STAGED_PATCH_CHARS),
    ]);
    lines.join("\n")
}

/// Longest commit log and diff stat passed to the model when it writes a pull request.
const MAX_PULL_REQUEST_LOG_CHARS: usize = 12_000;
const MAX_PULL_REQUEST_DIFF_STAT_CHARS: usize = 8_000;

/// The prompt asking for a pull request title and description. The reply has the same
/// `{subject, body}` shape as a commit message (subject is the title, body the Markdown
/// description), so it is read with [`commit_message_from_json`] / [`commit_message_from_text`].
/// Long inputs are cut so the prompt stays within a quick model call.
pub fn pull_request_prompt(
    head_branch: &str,
    base_branch: &str,
    commit_log: &str,
    diff_stat: &str,
) -> String {
    [
        "You write pull request titles and descriptions.".to_string(),
        "Return a JSON object with keys: subject, body.".to_string(),
        "Rules:".to_string(),
        "- subject is the pull request title: imperative, <= 72 chars, no trailing period".to_string(),
        "- body is a short Markdown description: a one-paragraph summary, then a bullet list of the notable changes".to_string(),
        "- describe only what the commits and diff show; do not invent testing or issue numbers".to_string(),
        String::new(),
        format!("Branch: {head_branch} -> {base_branch}"),
        String::new(),
        "Commits:".to_string(),
        limit_section(commit_log, MAX_PULL_REQUEST_LOG_CHARS),
        String::new(),
        "Diff stat:".to_string(),
        limit_section(diff_stat, MAX_PULL_REQUEST_DIFF_STAT_CHARS),
    ]
    .join("\n")
}

/// JSON Schema of the reply, for providers that enforce structured output.
pub fn commit_message_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "subject": { "type": "string" },
            "body": { "type": "string" }
        },
        "required": ["subject", "body"],
        "additionalProperties": false
    })
}

/// The prompt asking for a short thread title from the first user message (and assistant reply
/// when available). Long inputs are cut so the prompt stays within what a quick call can take.
pub fn thread_title_prompt(
    user_message: &str,
    assistant_reply: Option<&str>,
    instructions: Option<&str>,
) -> String {
    let mut lines: Vec<String> = [
        "You write concise titles for coding assistant threads.",
        "Return a JSON object with key: title.",
        "Rules:",
        "- title must be 3 to 8 words summarizing the main task or topic",
        "- <= 60 chars, one line, no surrounding quotes, no trailing period",
    ]
    .iter()
    .map(|line| (*line).to_string())
    .collect();

    if let Some(instructions) = instructions.map(str::trim).filter(|text| !text.is_empty()) {
        lines.push(String::new());
        lines.push("Additional instructions:".to_string());
        lines.push(limit_section(instructions, MAX_STYLE_INSTRUCTIONS_CHARS));
    }

    lines.push(String::new());
    lines.push("First user message:".to_string());
    lines.push(limit_section(
        user_message.trim(),
        MAX_THREAD_TITLE_USER_MESSAGE_CHARS,
    ));

    if let Some(reply) = assistant_reply
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        lines.push(String::new());
        lines.push("First assistant reply:".to_string());
        lines.push(limit_section(reply, MAX_THREAD_TITLE_ASSISTANT_REPLY_CHARS));
    }

    lines.join("\n")
}

/// JSON Schema of the thread title reply, for providers that enforce structured output.
pub fn thread_title_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "title": { "type": "string" }
        },
        "required": ["title"],
        "additionalProperties": false
    })
}

/// Reads a `{title}` reply object and normalizes it to one line without surrounding quotes or a
/// trailing period, capped at 60 characters.
///
/// # Errors
/// Fails when `title` is missing, not a string, or empty after sanitization.
pub fn thread_title_from_json(value: &Value) -> Result<String, String> {
    let Some(raw) = value.get("title").and_then(Value::as_str) else {
        return Err("the reply has no title".to_string());
    };
    sanitize_thread_title(raw)
}

/// Reads a `{title}` reply object out of free text. Agents that cannot enforce a schema may wrap
/// it in prose or a code fence.
///
/// # Errors
/// Fails when the text holds no JSON object with a non-empty string `title`.
pub fn thread_title_from_text(text: &str) -> Result<String, String> {
    match extract_json_object(text) {
        Some(value) => thread_title_from_json(&value),
        None => Err("the reply was not a JSON object".to_string()),
    }
}

/// The prompt asking for a concise predicted next user message after a settled assistant turn.
pub fn prompt_suggestion_prompt(last_user_message: &str, last_assistant_reply: &str) -> String {
    let lines: Vec<String> = vec![
        "You predict the user's most likely next message in a coding assistant conversation."
            .to_string(),
        "Return a JSON object with key: suggestion.".to_string(),
        "Rules:".to_string(),
        "- suggestion must be a short, natural next prompt the user might type (<= 140 chars, one line)"
            .to_string(),
        "- write from the user's perspective (e.g., \"Run the tests\", \"Now wire this into the settings panel\")"
            .to_string(),
        "- no surrounding quotes, no markdown fences, no preamble".to_string(),
        "- return an empty string if there is no clear next step".to_string(),
        String::new(),
        "Last user message:".to_string(),
        limit_section(
            last_user_message.trim(),
            MAX_PROMPT_SUGGESTION_CONTEXT_CHARS,
        ),
        String::new(),
        "Last assistant reply:".to_string(),
        limit_section(
            last_assistant_reply.trim(),
            MAX_PROMPT_SUGGESTION_CONTEXT_CHARS,
        ),
    ];
    lines.join("\n")
}

/// JSON Schema of the prompt suggestion reply, for providers that enforce structured output.
pub fn prompt_suggestion_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "suggestion": { "type": "string" }
        },
        "required": ["suggestion"],
        "additionalProperties": false
    })
}

/// Reads a `{suggestion}` reply object and normalizes it to one concise line, or `Ok(None)` when
/// the model declined to suggest a follow-up.
///
/// # Errors
/// Fails when `suggestion` is missing or not a string.
pub fn prompt_suggestion_from_json(value: &Value) -> Result<Option<String>, String> {
    let Some(raw) = value.get("suggestion").and_then(Value::as_str) else {
        return Err("the reply has no suggestion".to_string());
    };
    Ok(sanitize_prompt_suggestion(raw))
}

/// Reads a `{suggestion}` reply object out of free text.
///
/// # Errors
/// Fails when the text holds no JSON object with a string `suggestion`.
pub fn prompt_suggestion_from_text(text: &str) -> Result<Option<String>, String> {
    match extract_json_object(text) {
        Some(value) => prompt_suggestion_from_json(&value),
        None => Err("the reply was not a JSON object".to_string()),
    }
}

/// Normalizes a generated follow-up suggestion to one line without surrounding quotes, capped at
/// 140 characters. Empty or sentinel `"none"` responses become `None`.
fn sanitize_prompt_suggestion(raw: &str) -> Option<String> {
    let first_line = match raw.trim().lines().next() {
        Some(line) => line.trim(),
        None => "",
    };
    let mut cleaned = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let before = cleaned.clone();
        let trimmed = cleaned.trim();
        let stripped = if let Some(inner) = trimmed
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('`')
            .and_then(|rest| rest.strip_suffix('`'))
        {
            inner
        } else {
            trimmed
        };
        cleaned = stripped.trim().to_string();
        if cleaned == before {
            break;
        }
    }
    let truncated: String = cleaned.chars().take(MAX_PROMPT_SUGGESTION_CHARS).collect();
    let final_text = truncated.trim();
    if final_text.is_empty() || final_text.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(final_text.to_string())
    }
}

/// Reads a `{subject, body}` reply object.
///
/// # Errors
/// Fails when `subject` or `body` is missing or not a string.
pub fn commit_message_from_json(
    value: &Value,
    style: &CommitStyle,
) -> Result<CommitMessage, String> {
    let subject = value.get("subject").and_then(Value::as_str);
    let body = value.get("body").and_then(Value::as_str);
    match (subject, body) {
        (Some(subject), Some(body)) => Ok(CommitMessage {
            subject: if style.conventional_commits {
                sanitize_subject(&lowercase_conventional_description(subject.trim()))
            } else {
                sanitize_subject(subject)
            },
            body: body.trim().to_string(),
        }),
        _ => Err("the reply has no subject and body".to_string()),
    }
}

/// Reads the reply object out of free text. Agents that cannot enforce a schema may wrap it in
/// prose or a code fence.
///
/// # Errors
/// Fails when the text holds no JSON object with a string `subject` and `body`.
pub fn commit_message_from_text(text: &str, style: &CommitStyle) -> Result<CommitMessage, String> {
    match extract_json_object(text) {
        Some(value) => commit_message_from_json(&value, style),
        None => Err("the reply was not a JSON object".to_string()),
    }
}

/// The outermost `{...}` in `text`, if it parses as a JSON object.
pub(crate) fn extract_json_object(text: &str) -> Option<Value> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return None;
    };
    if end < start {
        return None;
    }
    match serde_json::from_str::<Value>(&text[start..=end]) {
        Ok(value) if value.is_object() => Some(value),
        _ => None,
    }
}

/// Lowercases the first word after a Conventional Commit prefix (`feat(web)!: Add` becomes
/// `feat(web)!: add`). A word followed by another capital or a digit, such as `API` or `V2`, is
/// left alone; so is a subject without the prefix.
fn lowercase_conventional_description(subject: &str) -> String {
    let Some(colon) = subject.find(": ") else {
        return subject.to_string();
    };
    let (prefix, description) = (&subject[..colon], &subject[colon + 2..]);
    if !is_conventional_prefix(prefix) || !description.starts_with(|c: char| c.is_ascii_uppercase())
    {
        return subject.to_string();
    }
    let word_end = match description[1..].find(|c: char| !c.is_ascii_lowercase()) {
        Some(offset) => offset + 1,
        None => description.len(),
    };
    if description[word_end..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return subject.to_string();
    }
    format!(
        "{prefix}: {}{}",
        description[..word_end].to_ascii_lowercase(),
        &description[word_end..]
    )
}

/// `type`, `type(scope)` or either with a trailing `!`, where `type` is lowercase ASCII letters.
fn is_conventional_prefix(prefix: &str) -> bool {
    let prefix = match prefix.strip_suffix('!') {
        Some(stripped) => stripped,
        None => prefix,
    };
    let (kind, is_scope_valid) = match prefix.find('(') {
        Some(open) => {
            let scope = &prefix[open + 1..];
            let is_valid = match scope.strip_suffix(')') {
                Some(inner) => !inner.contains([')', '\n']),
                None => false,
            };
            (&prefix[..open], is_valid)
        }
        None => (prefix, true),
    };
    is_scope_valid && !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase())
}

/// Keeps the first `max_chars` characters and marks the cut.
fn limit_section(value: &str, max_chars: usize) -> String {
    match value.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}\n\n[truncated]", &value[..cut]),
        None => value.to_string(),
    }
}

/// First line, without trailing periods, cut to 72 characters.
fn sanitize_subject(raw: &str) -> String {
    let first_line = match raw.trim().lines().next() {
        Some(line) => line.trim(),
        None => "",
    };
    let without_period = first_line.trim_end_matches('.').trim();
    let subject: String = without_period.chars().take(MAX_SUBJECT_CHARS).collect();
    let subject = subject.trim_end();
    if subject.is_empty() {
        FALLBACK_SUBJECT.to_string()
    } else {
        subject.to_string()
    }
}

/// Normalizes a generated thread title to one line, stripping surrounding quotes and trailing
/// periods and capping at 60 characters.
fn sanitize_thread_title(raw: &str) -> Result<String, String> {
    let first_line = match raw.trim().lines().next() {
        Some(line) => line.trim(),
        None => "",
    };
    let mut cleaned = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let before = cleaned.clone();
        let trimmed = cleaned.trim();
        let stripped = if let Some(inner) = trimmed
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('`')
            .and_then(|rest| rest.strip_suffix('`'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('“')
            .and_then(|rest| rest.strip_suffix('”'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('‘')
            .and_then(|rest| rest.strip_suffix('’'))
        {
            inner
        } else {
            trimmed
                .trim_matches(|c| matches!(c, '"' | '`' | '“' | '”'))
                .trim_end_matches('.')
                .trim()
        };
        cleaned = stripped.trim().to_string();
        if cleaned == before {
            break;
        }
    }
    let capped: String = cleaned.chars().take(MAX_THREAD_TITLE_CHARS).collect();
    let final_title = capped.trim_end().trim_end_matches('.').trim_end();
    if final_title.is_empty() {
        Err("the reply had an empty title".to_string())
    } else {
        Ok(final_title.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_names_branch_and_cuts_long_patches() {
        let patch = "x".repeat(MAX_STAGED_PATCH_CHARS + 10);
        let prompt = commit_message_prompt(
            Some("main"),
            "M\tsrc/lib.rs",
            &patch,
            &CommitStyle::default(),
        );
        assert!(prompt.contains("Branch: main"));
        assert!(prompt.contains("M\tsrc/lib.rs"));
        assert!(prompt.ends_with("[truncated]"));

        let detached = commit_message_prompt(None, "", "", &CommitStyle::default());
        assert!(detached.contains("Branch: (detached)"));
        assert!(!detached.contains("Additional instructions:"));
    }

    #[test]
    fn pull_request_prompt_names_branches_and_reads_back_as_title_and_body() {
        let log = "y".repeat(MAX_PULL_REQUEST_LOG_CHARS + 10);
        let prompt = pull_request_prompt("feat/login", "main", &log, " 2 files changed");
        assert!(prompt.contains("Branch: feat/login -> main"));
        assert!(prompt.contains("2 files changed"));
        assert!(prompt.contains("[truncated]"));

        let reply = "Here you go:\n{\"subject\": \"Add login form\", \"body\": \"Adds a form.\"}";
        let message = match commit_message_from_text(reply, &CommitStyle::default()) {
            Ok(message) => message,
            Err(err) => panic!("reply should parse: {err}"),
        };
        assert_eq!(message.subject, "Add login form");
        assert_eq!(message.body, "Adds a form.");
    }

    #[test]
    fn subject_is_one_line_without_period_and_capped() {
        let long = format!("{}.", "a".repeat(100));
        let message = commit_message_from_json(
            &json!({ "subject": long, "body": "" }),
            &CommitStyle::default(),
        );
        assert_eq!(
            message,
            Ok(CommitMessage {
                subject: "a".repeat(MAX_SUBJECT_CHARS),
                body: String::new(),
            })
        );

        let multi = commit_message_from_json(
            &json!({ "subject": "Fix it.\nmore", "body": " - b \n" }),
            &CommitStyle::default(),
        );
        assert_eq!(
            multi,
            Ok(CommitMessage {
                subject: "Fix it".to_string(),
                body: "- b".to_string(),
            })
        );

        let blank = commit_message_from_json(
            &json!({ "subject": "...", "body": "" }),
            &CommitStyle::default(),
        );
        assert_eq!(
            blank.map(|message| message.subject),
            Ok(FALLBACK_SUBJECT.to_string())
        );
    }

    #[test]
    fn reads_reply_wrapped_in_prose() {
        let reply = "Here you go:\n```json\n{\"subject\": \"Add login\", \"body\": \"\"}\n```";
        assert_eq!(
            commit_message_from_text(reply, &CommitStyle::default())
                .map(|message| message.to_git_message()),
            Ok("Add login".to_string())
        );
        assert!(commit_message_from_text("no json here", &CommitStyle::default()).is_err());
        assert!(commit_message_from_text("{\"subject\": 1}", &CommitStyle::default()).is_err());
    }

    #[test]
    fn git_message_separates_body() {
        let message = CommitMessage {
            subject: "Add login".to_string(),
            body: "- form".to_string(),
        };
        assert_eq!(message.to_git_message(), "Add login\n\n- form");
    }

    #[test]
    fn styles_add_instructions_to_the_prompt() {
        let conventional =
            commit_message_prompt(None, "", "", &CommitStyle::conventional_commits());
        assert!(conventional.contains("Additional instructions:\nUse Conventional Commits"));

        let custom = commit_message_prompt(None, "", "", &CommitStyle::custom("  Use emoji.  "));
        assert!(custom.contains("Additional instructions:\nUse emoji.\n\nBranch:"));
        assert_eq!(CommitStyle::custom("   ").instructions, "");

        let subjects = vec!["feat: add a".to_string(), "fix: b".to_string()];
        let repo = CommitStyle::repo_conventions(&subjects, "agents rules", "agents rules");
        assert_eq!(
            repo.instructions,
            format!(
                "{REPO_CONVENTIONS_INSTRUCTIONS}\n\nRecent commit subjects from this repository:\nfeat: add a\nfix: b\n\nLocal AGENTS.md:\nagents rules"
            )
        );
        let bare = CommitStyle::repo_conventions(&[], "", "claude rules");
        assert_eq!(
            bare.instructions,
            format!("{REPO_CONVENTIONS_INSTRUCTIONS}\n\nLocal CLAUDE.md:\nclaude rules")
        );
        assert_eq!(
            CommitStyle::repo_conventions(&[], "", "").instructions,
            REPO_CONVENTIONS_INSTRUCTIONS
        );
    }

    #[test]
    fn conventional_style_lowercases_the_description_but_not_acronyms() {
        let style = CommitStyle::conventional_commits();
        let subject = |raw: &str| {
            commit_message_from_json(&json!({ "subject": raw, "body": "" }), &style)
                .map(|message| message.subject)
        };
        assert_eq!(
            subject("feat(web)!: Add recorder."),
            Ok("feat(web)!: add recorder".to_string())
        );
        assert_eq!(subject("fix: Update"), Ok("fix: update".to_string()));
        assert_eq!(
            subject("fix: API timeout"),
            Ok("fix: API timeout".to_string())
        );
        assert_eq!(subject("fix: V2 parser"), Ok("fix: V2 parser".to_string()));
        assert_eq!(subject("Fix: Thing"), Ok("Fix: Thing".to_string()));
        assert_eq!(subject("Add login"), Ok("Add login".to_string()));

        let plain = commit_message_from_json(
            &json!({ "subject": "fix: Update", "body": "" }),
            &CommitStyle::default(),
        );
        assert_eq!(
            plain.map(|message| message.subject),
            Ok("fix: Update".to_string())
        );
    }

    #[test]
    fn thread_title_prompt_bounds_sections_and_includes_optional_context() {
        let long_user = "u".repeat(MAX_THREAD_TITLE_USER_MESSAGE_CHARS + 20);
        let long_assistant = "a".repeat(MAX_THREAD_TITLE_ASSISTANT_REPLY_CHARS + 20);
        let prompt = thread_title_prompt(
            &long_user,
            Some(&long_assistant),
            Some("  Prefer verb-first phrasing.  "),
        );
        assert!(prompt.contains("Additional instructions:\nPrefer verb-first phrasing."));
        assert!(prompt.contains("First user message:\n"));
        assert!(prompt.contains("First assistant reply:\n"));
        assert!(prompt.contains("[truncated]"));

        let minimal = thread_title_prompt("Fix login bug", None, Some("   "));
        assert!(!minimal.contains("Additional instructions:"));
        assert!(!minimal.contains("First assistant reply:"));
        assert!(minimal.contains("First user message:\nFix login bug"));
    }

    #[test]
    fn thread_title_sanitizes_quotes_periods_newlines_and_length() {
        assert_eq!(
            thread_title_from_json(&json!({ "title": "\"Fix login redirect bug.\"" })),
            Ok("Fix login redirect bug".to_string())
        );
        assert_eq!(
            thread_title_from_json(&json!({ "title": "'Add dark mode toggle.'" })),
            Ok("Add dark mode toggle".to_string())
        );
        assert_eq!(
            thread_title_from_json(&json!({ "title": "`Refactor auth middleware`" })),
            Ok("Refactor auth middleware".to_string())
        );
        assert_eq!(
            thread_title_from_json(
                &json!({ "title": "Fix   session\ttoken\nIgnored second line" })
            ),
            Ok("Fix session token".to_string())
        );

        let long_title = format!("{}.", "w".repeat(90));
        let capped = match thread_title_from_json(&json!({ "title": long_title })) {
            Ok(title) => title,
            Err(err) => panic!("long title should sanitize: {err}"),
        };
        assert_eq!(capped.chars().count(), MAX_THREAD_TITLE_CHARS);
        assert_eq!(capped, "w".repeat(MAX_THREAD_TITLE_CHARS));

        assert!(thread_title_from_json(&json!({ "title": "   " })).is_err());
        assert!(thread_title_from_json(&json!({ "title": "\"...\"" })).is_err());
        assert!(thread_title_from_json(&json!({ "title": 42 })).is_err());
    }

    #[test]
    fn thread_title_from_text_extracts_json_wrapped_in_prose() {
        let reply = "Sure, here is a title:\n```json\n{\"title\": \"Fix WebSocket reconnect handling.\"}\n```";
        assert_eq!(
            thread_title_from_text(reply),
            Ok("Fix WebSocket reconnect handling".to_string())
        );
        assert!(thread_title_from_text("no json here").is_err());
        assert!(thread_title_from_text("{\"title\": \"\"}").is_err());
    }
}

/// How a worktree branch is named from the first message (Settings → Worktrees → Branch naming).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BranchNamingMode {
    /// A fixed prefix, then the model's short description: `<prefix>/add-search`.
    Static,
    /// The model picks a type prefix as well: `feat/add-search`.
    Semantic,
    /// The model returns the whole name, following the user's instructions.
    Custom,
}

const MAX_BRANCH_FRAGMENT_CHARS: usize = 64;

/// The prompt asking for a branch name for the work the first user message describes.
pub fn branch_name_prompt(
    user_message: &str,
    mode: BranchNamingMode,
    instructions: Option<&str>,
) -> String {
    let mut lines: Vec<String> = vec![
        "You name git branches for coding assistant tasks.".to_string(),
        "Return a JSON object with key: branch.".to_string(),
        "Rules:".to_string(),
    ];
    match mode {
        BranchNamingMode::Static => {
            lines.push("- branch is 2 to 6 lowercase words joined by hyphens".to_string());
            lines.push("- no slashes, no prefix such as feat/".to_string());
        }
        BranchNamingMode::Semantic => {
            lines.push(
                "- branch is <type>/<description>: type is one of feat, fix, refactor, docs, test, chore, perf"
                    .to_string(),
            );
            lines.push("- description is 2 to 6 lowercase words joined by hyphens".to_string());
        }
        BranchNamingMode::Custom => {
            lines.push("- branch is the complete branch name; nothing is added to it".to_string());
            lines.push("- it must be a valid git branch name without spaces".to_string());
        }
    }
    lines.push("- describe the work, not the tools; at most 60 characters".to_string());
    if let Some(instructions) = instructions.map(str::trim).filter(|text| !text.is_empty()) {
        lines.push(String::new());
        lines.push("Additional instructions:".to_string());
        lines.push(limit_section(instructions, MAX_STYLE_INSTRUCTIONS_CHARS));
    }
    lines.push(String::new());
    lines.push("First user message:".to_string());
    lines.push(limit_section(
        user_message.trim(),
        MAX_THREAD_TITLE_USER_MESSAGE_CHARS,
    ));
    lines.join("\n")
}

/// JSON Schema of the branch name reply.
pub fn branch_name_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "branch": { "type": "string" } },
        "required": ["branch"],
        "additionalProperties": false
    })
}

/// A branch name fragment in one lowercase, hyphenated spelling (T3's `sanitizeBranchFragment`).
pub fn sanitize_branch_fragment(raw: &str) -> String {
    let lowered: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, '\'' | '"' | '`'))
        .collect();
    let mut out = String::new();
    for ch in lowered.chars() {
        let mapped = if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '/' {
            ch
        } else {
            '-'
        };
        let last = out.chars().last();
        if (mapped == '-' && last == Some('-')) || (mapped == '/' && last == Some('/')) {
            continue;
        }
        out.push(mapped);
    }
    let is_edge = |ch: char| matches!(ch, '.' | '/' | '_' | '-');
    let trimmed: String = out
        .trim_matches(is_edge)
        .chars()
        .take(MAX_BRANCH_FRAGMENT_CHARS)
        .collect();
    let trimmed = trimmed.trim_end_matches(is_edge).to_string();
    if trimmed.is_empty() {
        "update".to_string()
    } else {
        trimmed
    }
}

/// The branch name for `mode` from the model's `{branch}` reply.
///
/// # Errors
/// Fails when `branch` is missing or empty.
pub fn branch_name_from_json(
    value: &Value,
    mode: BranchNamingMode,
    prefix: &str,
) -> Result<String, String> {
    let Some(raw) = value.get("branch").and_then(Value::as_str) else {
        return Err("the reply has no branch".to_string());
    };
    if raw.trim().is_empty() {
        return Err("the reply's branch is empty".to_string());
    }
    Ok(match mode {
        BranchNamingMode::Custom => raw.split_whitespace().collect::<Vec<_>>().join("-"),
        BranchNamingMode::Semantic => sanitize_branch_fragment(raw),
        BranchNamingMode::Static => {
            let fragment = sanitize_branch_fragment(&raw.replace('/', "-"));
            let prefix: Vec<String> = prefix
                .split('/')
                .map(|part| {
                    let cleaned: String = part
                        .chars()
                        .map(|ch| {
                            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                                ch
                            } else {
                                '-'
                            }
                        })
                        .collect();
                    cleaned.trim_matches('-').to_string()
                })
                .filter(|part| !part.is_empty())
                .collect();
            if prefix.is_empty() {
                fragment
            } else {
                format!("{}/{fragment}", prefix.join("/"))
            }
        }
    })
}

/// Reads a `{branch}` reply object out of free text.
///
/// # Errors
/// Fails when the text holds no JSON object with a non-empty string `branch`.
pub fn branch_name_from_text(
    text: &str,
    mode: BranchNamingMode,
    prefix: &str,
) -> Result<String, String> {
    match extract_json_object(text) {
        Some(value) => branch_name_from_json(&value, mode, prefix),
        None => Err("the reply was not a JSON object".to_string()),
    }
}

#[cfg(test)]
mod branch_name_tests {
    use super::*;

    #[test]
    fn formats_branch_names_per_mode() {
        let reply = json!({ "branch": "Add Search Box!" });
        assert_eq!(
            branch_name_from_json(&reply, BranchNamingMode::Static, "kc"),
            Ok("kc/add-search-box".to_string())
        );
        assert_eq!(
            branch_name_from_json(&reply, BranchNamingMode::Static, " team / me "),
            Ok("team/me/add-search-box".to_string())
        );
        assert_eq!(
            branch_name_from_json(
                &json!({ "branch": "feat/Add search" }),
                BranchNamingMode::Semantic,
                ""
            ),
            Ok("feat/add-search".to_string())
        );
        assert_eq!(
            branch_name_from_json(
                &json!({ "branch": "julius/ABC-12 fix" }),
                BranchNamingMode::Custom,
                ""
            ),
            Ok("julius/ABC-12-fix".to_string())
        );
        assert!(branch_name_from_json(&json!({}), BranchNamingMode::Static, "kc").is_err());
        assert_eq!(sanitize_branch_fragment("..."), "update");
    }

    #[test]
    fn prompt_mentions_mode_rules_and_instructions() {
        let prompt = branch_name_prompt("Fix login", BranchNamingMode::Custom, Some("Use ABC-"));
        assert!(prompt.contains("complete branch name"));
        assert!(prompt.contains("Use ABC-"));
        assert!(prompt.contains("Fix login"));
    }

    #[test]
    fn parses_and_sanitizes_prompt_suggestions() {
        assert_eq!(
            prompt_suggestion_from_json(&json!({ "suggestion": "  \"Run the unit tests\"  " })),
            Ok(Some("Run the unit tests".to_string()))
        );
        assert_eq!(
            prompt_suggestion_from_text("```json\n{\"suggestion\": \"Commit these changes\"}\n```"),
            Ok(Some("Commit these changes".to_string()))
        );
        assert_eq!(
            prompt_suggestion_from_json(&json!({ "suggestion": "   " })),
            Ok(None)
        );
        assert_eq!(
            prompt_suggestion_from_json(&json!({ "suggestion": "none" })),
            Ok(None)
        );
        assert!(prompt_suggestion_from_json(&json!({})).is_err());

        let long = "a".repeat(200);
        assert_eq!(
            prompt_suggestion_from_json(&json!({ "suggestion": long })),
            Ok(Some("a".repeat(MAX_PROMPT_SUGGESTION_CHARS)))
        );
    }
}
