//! Runs a vetted GitHub CLI (`gh`) command for the pull request and issue pages. The client
//! builds the arguments and maps `gh`'s JSON to its own shapes; this module only checks that the
//! command is one of the read/review verbs those pages use, runs it with prompts disabled, and
//! reports what it printed. A missing `gh` is `GitError::NotFound`, so callers can tell "install
//! gh" apart from a command that ran and failed (unauthenticated, no such pull request).

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use crate::GitError;
use crate::pr::run_gh;

/// A pull request page read (activity, file contents) can take a while on large repositories.
pub const GH_CLI_TIMEOUT: Duration = Duration::from_secs(60);

/// Most arguments one command may carry; the pages never need more than a few dozen.
const MAX_GH_ARGS: usize = 256;
/// Bytes one argument or the stdin body may carry (GraphQL queries are the largest arguments).
const MAX_GH_ARG_BYTES: usize = 64 * 1024;
const MAX_GH_STDIN_BYTES: usize = 1024 * 1024;

/// `gh <group> <verb>` pairs the pages may run. `api` takes any endpoint as its second argument;
/// `pr checkout`, `repo clone` and other commands that write to the checkout are absent on purpose.
const ALLOWED_GH_COMMANDS: &[(&str, &[&str])] = &[
    (
        "pr",
        &[
            "list",
            "view",
            "checks",
            "diff",
            "merge",
            "close",
            "reopen",
            "ready",
            "comment",
            "edit",
            "review",
            "update-branch",
        ],
    ),
    (
        "issue",
        &[
            "list", "view", "create", "comment", "edit", "close", "reopen",
        ],
    ),
    ("auth", &["status"]),
    ("repo", &["view"]),
];

/// What a finished `gh` command printed, decoded as UTF-8 (lossily).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhCliOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Checks that `args` is an allowed `gh` command with arguments of a sane size.
///
/// # Errors
/// `InvalidInput` naming what was refused.
pub fn validate_gh_cli_args(args: &[String]) -> Result<(), GitError> {
    if args.len() > MAX_GH_ARGS {
        return Err(GitError::InvalidInput(format!(
            "gh command has more than {MAX_GH_ARGS} arguments"
        )));
    }
    if let Some(bad) = args
        .iter()
        .find(|arg| arg.contains('\0') || arg.len() > MAX_GH_ARG_BYTES)
    {
        let preview: String = bad.chars().take(40).collect();
        return Err(GitError::InvalidInput(format!(
            "gh argument is too long or holds a NUL byte: {preview}"
        )));
    }
    let mut words = args.iter().map(String::as_str);
    let (Some(group), Some(verb)) = (words.next(), words.next()) else {
        return Err(GitError::InvalidInput(
            "gh command needs a command and a subcommand".to_string(),
        ));
    };
    if group == "api" {
        return if verb.starts_with('-') {
            Err(GitError::InvalidInput(
                "gh api needs the endpoint first".to_string(),
            ))
        } else {
            Ok(())
        };
    }
    let allowed = ALLOWED_GH_COMMANDS
        .iter()
        .any(|(name, verbs)| *name == group && verbs.contains(&verb));
    if allowed {
        Ok(())
    } else {
        Err(GitError::InvalidInput(format!(
            "gh {group} {verb} is not a command KingsCode runs"
        )))
    }
}

/// Runs the vetted `gh` command `args` in `cwd` with `env_map` as its whole environment,
/// feeding `stdin_text` to it when given (for `--body-file -` and `--input -`). A non-zero exit
/// is a successful call with `success: false`; `gh pr checks` exits non-zero while checks fail or
/// are pending yet still prints its JSON.
///
/// # Errors
/// `InvalidInput` for a refused command; `NotFound` when `gh` is not installed; `Io` or
/// `Timeout` when it could not be run to completion.
pub async fn run_gh_cli(
    cwd: &Path,
    env_map: &HashMap<String, String>,
    args: &[String],
    stdin_text: Option<&str>,
) -> Result<GhCliOutput, GitError> {
    if let Err(err) = validate_gh_cli_args(args) {
        return Err(err);
    }
    if stdin_text.is_some_and(|text| text.len() > MAX_GH_STDIN_BYTES) {
        return Err(GitError::InvalidInput(
            "gh input is larger than 1 MiB".to_string(),
        ));
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match run_gh(cwd, env_map, &arg_refs, stdin_text, GH_CLI_TIMEOUT).await {
        Ok(output) => Ok(GhCliOutput {
            success: output.success,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_string()).collect()
    }

    #[test]
    fn allows_the_page_commands() {
        for command in [
            &["pr", "list", "--json", "number"][..],
            &["pr", "merge", "12", "--squash"],
            &["issue", "view", "3", "--json", "title"],
            &["api", "graphql", "-f", "query=query{viewer{login}}"],
            &["api", "repos/o/r/contents/a.ts"],
            &["auth", "status"],
        ] {
            assert!(
                validate_gh_cli_args(&args(command)).is_ok(),
                "{command:?} should be allowed"
            );
        }
    }

    #[test]
    fn refuses_other_commands() {
        for command in [
            &[][..],
            &["pr"],
            &["pr", "checkout", "12"],
            &["repo", "clone", "o/r"],
            &["auth", "login"],
            &["extension", "install", "x"],
            &["api", "--method", "DELETE"],
        ] {
            assert!(
                validate_gh_cli_args(&args(command)).is_err(),
                "{command:?} should be refused"
            );
        }
    }

    #[test]
    fn refuses_nul_bytes_and_oversized_arguments() {
        assert!(validate_gh_cli_args(&args(&["pr", "view", "1\0"])).is_err());
        let huge = "x".repeat(MAX_GH_ARG_BYTES + 1);
        assert!(validate_gh_cli_args(&args(&["pr", "comment", huge.as_str()])).is_err());
    }
}
