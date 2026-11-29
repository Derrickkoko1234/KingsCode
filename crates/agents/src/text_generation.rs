//! Commit messages written by a provider: the prompt T3 Code sends, the reply schema, and
//! reading the `{subject, body}` object a provider returns.

use serde_json::{Value, json};

/// Git tooling wraps subjects past this; longer generated subjects are cut here.
const MAX_SUBJECT_CHARS: usize = 72;
const MAX_STAGED_SUMMARY_CHARS: usize = 6_000;
const MAX_STAGED_PATCH_CHARS: usize = 40_000;
const FALLBACK_SUBJECT: &str = "Update project files";
const MAX_STYLE_INSTRUCTIONS_CHARS: usize = 20_000;

/// T3 Code's instructions for the Conventional Commits writing style.
const CONVENTIONAL_COMMITS_INSTRUCTIONS: &str = "Use Conventional Commits when generating commit subjects. Prefer the narrowest accurate type and include a scope only when it is obvious from the diff. Start the description after the colon with a lowercase word, never a proper noun or acronym, because commitlint rejects a capitalized description.";
/// T3 Code's instructions for the repository conventions writing style (the default).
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
}
