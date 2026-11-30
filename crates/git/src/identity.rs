//! A repository's identity for grouping projects: its work tree root and primary remote.

use std::collections::BTreeMap;
use std::path::Path;

use crate::runner::{DEFAULT_GIT_READ_TIMEOUT, GitRunner};

/// The work tree root and primary remote of the repository holding a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryIdentityInfo {
    pub root_path: String,
    pub remote_name: Option<String>,
    pub remote_url: Option<String>,
}

/// Picks `origin`, else the first remote in `git config --get-regexp` output order.
pub fn primary_remote(config_output: &str) -> Option<(String, String)> {
    let remotes: Vec<(String, String)> = config_output
        .lines()
        .filter_map(|line| {
            let Some((key, url)) = line.trim().split_once(' ') else {
                return None;
            };
            let Some(name) = key
                .strip_prefix("remote.")
                .and_then(|rest| rest.strip_suffix(".url"))
            else {
                return None;
            };
            let url = url.trim();
            if name.is_empty() || url.is_empty() {
                return None;
            }
            Some((name.to_string(), url.to_string()))
        })
        .collect();
    remotes
        .iter()
        .find(|(name, _)| name == "origin")
        .or_else(|| remotes.first())
        .cloned()
}

/// Reads the identity of the repository holding `cwd`; `None` when it is not in one.
pub async fn repository_identity(
    runner: &GitRunner,
    env: &BTreeMap<String, String>,
    cwd: &Path,
) -> Option<RepositoryIdentityInfo> {
    let Ok(root) = runner.repo_root(cwd, env).await else {
        return None;
    };
    let remotes = runner
        .run(
            &root,
            env,
            &["config", "--get-regexp", r"^remote\..*\.url$"],
            true,
            DEFAULT_GIT_READ_TIMEOUT,
            None,
        )
        .await
        .ok();
    let primary = remotes
        .filter(|out| out.success)
        .and_then(|out| primary_remote(&out.stdout_lossy()));
    Some(RepositoryIdentityInfo {
        root_path: root.display().to_string(),
        remote_name: primary.as_ref().map(|(name, _)| name.clone()),
        remote_url: primary.map(|(_, url)| url),
    })
}

#[cfg(test)]
mod tests {
    use super::primary_remote;

    #[test]
    fn prefers_origin_then_first_remote() {
        let output = "remote.upstream.url git@github.com:a/b.git\nremote.origin.url https://github.com/c/d\n";
        assert_eq!(
            primary_remote(output),
            Some(("origin".to_string(), "https://github.com/c/d".to_string()))
        );
        assert_eq!(
            primary_remote("remote.fork.url https://x/y\n"),
            Some(("fork".to_string(), "https://x/y".to_string()))
        );
        assert_eq!(primary_remote(""), None);
    }
}
