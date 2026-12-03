//! Antigravity account quota, read by running `agy -p /usage --output-format json`.
//!
//! The CLI answers the `/usage` slash command locally, without a model turn, and reports two
//! quota groups (Gemini models, and Claude and GPT models), each with a 5-hour and a weekly
//! bucket. A `GEMINI_API_KEY` sign-in has no account quota, and the CLI exits with code 2.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use kingscode_protocol::{
    AcpAgentConfig, AgentUsageLimits, AgentUsageLimitsUnavailableReason, AgentUsageWindow,
    AgentUsageWindowKind,
};
use kingscode_env::shell::resolved_tokio_command;
use serde_json::Value;
use tokio::sync::watch;
use tracing::debug;

use crate::probe::wait_for_cancel;

const USAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// `agy -p` exits with this code when the slash command has nothing to show, such as `/usage`
/// for a Gemini API key.
const UNSUPPORTED_EXIT_CODE: i32 = 2;
const SESSION_WINDOW_MINS: u32 = 5 * 60;
const WEEK_WINDOW_MINS: u32 = 7 * 24 * 60;

/// Whether `agent` runs the Antigravity CLI.
pub(crate) fn is_antigravity(agent: &AcpAgentConfig) -> bool {
    Path::new(&agent.command)
        .file_stem()
        .and_then(|name| name.to_str())
        == Some("agy")
}

/// Runs the Antigravity CLI's `/usage` check for `agent`, or returns `None` for other agents.
pub(crate) async fn antigravity_usage_limits(
    agent: &AcpAgentConfig,
    env: &BTreeMap<String, String>,
    cwd: &Path,
    checked_at_ms: i64,
    cancel: watch::Receiver<bool>,
) -> Option<AgentUsageLimits> {
    if !is_antigravity(agent) {
        return None;
    }
    let mut cmd = resolved_tokio_command(&agent.command, env);
    cmd.args(["-p", "/usage", "--output-format", "json"])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::select! {
        output = tokio::time::timeout(USAGE_TIMEOUT, cmd.output()) => output,
        _ = wait_for_cancel(cancel) => return None,
    };
    let limits = match output {
        Ok(Ok(output)) => {
            usage_limits_from_output(output.status.code(), &output.stdout, checked_at_ms)
        }
        Ok(Err(err)) => {
            debug!(agent_id = %agent.id, "failed to run agy /usage: {err}");
            unavailable(
                checked_at_ms,
                AgentUsageLimitsUnavailableReason::ProbeFailed,
            )
        }
        Err(_) => {
            debug!(agent_id = %agent.id, "agy /usage timed out");
            unavailable(
                checked_at_ms,
                AgentUsageLimitsUnavailableReason::ProbeFailed,
            )
        }
    };
    Some(limits)
}

fn unavailable(checked_at_ms: i64, reason: AgentUsageLimitsUnavailableReason) -> AgentUsageLimits {
    AgentUsageLimits {
        checked_at_ms,
        windows: Vec::new(),
        zero_spend_cap: false,
        unavailable: Some(reason),
    }
}

/// Reads the limits from a finished `agy -p /usage --output-format json` run.
fn usage_limits_from_output(
    exit_code: Option<i32>,
    stdout: &[u8],
    checked_at_ms: i64,
) -> AgentUsageLimits {
    if exit_code == Some(UNSUPPORTED_EXIT_CODE) {
        return unavailable(
            checked_at_ms,
            AgentUsageLimitsUnavailableReason::Unsupported,
        );
    }
    let failed = unavailable(
        checked_at_ms,
        AgentUsageLimitsUnavailableReason::ProbeFailed,
    );
    if exit_code != Some(0) {
        return failed;
    }
    let Ok(response) = serde_json::from_slice::<Value>(stdout) else {
        return failed;
    };
    let command = response.get("command");
    if command.and_then(|c| c.get("name")).and_then(Value::as_str) != Some("usage") {
        return failed;
    }
    let Some(groups) = command
        .and_then(|c| c.get("data"))
        .and_then(|data| data.get("groups"))
        .and_then(Value::as_array)
    else {
        return failed;
    };
    let windows: Vec<AgentUsageWindow> = groups.iter().flat_map(group_windows).collect();
    if windows.is_empty() {
        return failed;
    }
    AgentUsageLimits {
        checked_at_ms,
        windows,
        zero_spend_cap: false,
        unavailable: None,
    }
}

fn group_windows(group: &Value) -> Vec<AgentUsageWindow> {
    let Some(group_name) = group.get("name").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
        return Vec::new();
    };
    buckets
        .iter()
        .filter_map(|bucket| bucket_window(group_name, bucket))
        .collect()
}

fn bucket_window(group_name: &str, bucket: &Value) -> Option<AgentUsageWindow> {
    let (Some(id), Some(remaining)) = (
        bucket.get("id").and_then(Value::as_str),
        bucket.get("remaining_fraction").and_then(Value::as_f64),
    ) else {
        return None;
    };
    let (kind, label, minutes) = match bucket.get("window").and_then(Value::as_str) {
        Some("5h") => (
            AgentUsageWindowKind::Session,
            "Session",
            Some(SESSION_WINDOW_MINS),
        ),
        Some("weekly") => (
            AgentUsageWindowKind::Weekly,
            "Weekly",
            Some(WEEK_WINDOW_MINS),
        ),
        _ => (AgentUsageWindowKind::Other, "Limit", None),
    };
    Some(AgentUsageWindow {
        id: id.to_string(),
        kind,
        label: format!("{label} \u{b7} {group_name}"),
        used_percent: ((1.0 - remaining) * 100.0).clamp(0.0, 100.0),
        resets_at: bucket
            .get("reset_time")
            .and_then(Value::as_str)
            .and_then(reset_time),
        window_duration_mins: minutes,
    })
}

/// A bucket that has not started counting reports the Unix epoch as its reset time.
fn reset_time(value: &str) -> Option<String> {
    value
        .parse::<jiff::Timestamp>()
        .ok()
        .filter(|timestamp| timestamp.as_second() > 0)
        .map(|_| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `agy -p /usage --output-format json` from agy 1.5.13, trimmed.
    const SAMPLE: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t38%\t2026-12-08T10:22:28Z\n","num_turns":0,"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.38414567708969116,"reset_time":"2026-12-08T10:22:28Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.9103169441223145,"reset_time":"2026-12-03T00:36:54Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.22111204266548157,"reset_time":"2026-12-05T11:56:50Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

    fn agent(command: &str) -> AcpAgentConfig {
        AcpAgentConfig {
            id: "antigravity-acp".to_string(),
            display_name: "Antigravity".to_string(),
            command: command.to_string(),
            args: vec!["acp".to_string()],
            default_model: None,
            enabled: true,
            provider: kingscode_protocol::ProviderKind::Acp,
            env: Vec::new(),
        }
    }

    #[test]
    fn recognizes_the_antigravity_cli() {
        assert!(is_antigravity(&agent("agy")));
        assert!(is_antigravity(&agent("/Users/me/.local/bin/agy")));
        assert!(!is_antigravity(&agent("codex-acp")));
        assert!(!is_antigravity(&agent("agy-wrapper")));
    }

    #[test]
    fn reads_both_quota_groups() {
        let limits = usage_limits_from_output(Some(0), SAMPLE.as_bytes(), 42);
        assert_eq!(limits.checked_at_ms, 42);
        assert_eq!(limits.unavailable, None);
        let rows: Vec<_> = limits
            .windows
            .iter()
            .map(|w| {
                (
                    w.id.as_str(),
                    w.kind,
                    w.label.as_str(),
                    w.used_percent.round(),
                    w.resets_at.as_deref(),
                    w.window_duration_mins,
                )
            })
            .collect();
        assert_eq!(
            rows,
            vec![
                (
                    "gemini-weekly",
                    AgentUsageWindowKind::Weekly,
                    "Weekly \u{b7} Gemini Models",
                    62.0,
                    Some("2026-12-08T10:22:28Z"),
                    Some(WEEK_WINDOW_MINS),
                ),
                (
                    "gemini-5h",
                    AgentUsageWindowKind::Session,
                    "Session \u{b7} Gemini Models",
                    9.0,
                    Some("2026-12-03T00:36:54Z"),
                    Some(SESSION_WINDOW_MINS),
                ),
                (
                    "3p-weekly",
                    AgentUsageWindowKind::Weekly,
                    "Weekly \u{b7} Claude and GPT models",
                    78.0,
                    Some("2026-12-05T11:56:50Z"),
                    Some(WEEK_WINDOW_MINS),
                ),
                (
                    "3p-5h",
                    AgentUsageWindowKind::Session,
                    "Session \u{b7} Claude and GPT models",
                    0.0,
                    None,
                    Some(SESSION_WINDOW_MINS),
                ),
            ]
        );
    }

    #[test]
    fn api_key_sign_ins_have_no_quota() {
        let limits = usage_limits_from_output(Some(UNSUPPORTED_EXIT_CODE), b"", 1);
        assert!(limits.windows.is_empty());
        assert_eq!(
            limits.unavailable,
            Some(AgentUsageLimitsUnavailableReason::Unsupported)
        );
    }

    #[test]
    fn other_failures_report_the_probe_as_failed() {
        let failed = Some(AgentUsageLimitsUnavailableReason::ProbeFailed);
        for (code, stdout) in [
            (Some(1), SAMPLE),
            (None, SAMPLE),
            (Some(0), "not json"),
            (Some(0), r#"{"status":"SUCCESS","response":"hi"}"#),
            (
                Some(0),
                r#"{"command":{"name":"usage","data":{"groups":[]}}}"#,
            ),
            (
                Some(0),
                r#"{"command":{"name":"quota","data":{"groups":[]}}}"#,
            ),
        ] {
            let limits = usage_limits_from_output(code, stdout.as_bytes(), 1);
            assert_eq!(limits.unavailable, failed, "{code:?} {stdout}");
        }
    }
}
