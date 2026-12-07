//! The UI's idle compaction setting, read the way `resolveIdleCompaction` reads it in the UI.

use kingscode_protocol::ProviderKind;
use serde_json::Value;

/// The UI provider instance of a Claude thread, or `None` for other agents, which would get
/// `/compact` as a plain prompt. The built-in native `claude-code` agent is the default
/// `claudeAgent` instance; other agents keep their id as the instance id
/// (`instanceIdForAgentId` in the adapter).
pub fn claude_instance_id(provider: ProviderKind, agent_id: &str) -> Option<&str> {
    if agent_id == "claude-code" {
        return Some("claudeAgent");
    }
    if provider == ProviderKind::ClaudeCode || agent_id == "claude-agent-acp" {
        return Some(agent_id);
    }
    agent_id.starts_with("claudeAgent_").then_some(agent_id)
}

/// The idle compaction mode for a provider instance under the UI's server `settings`: its own
/// override unless that is `default`, else the environment-wide one, else the legacy
/// `compactIdleThreads` flag, else `onReturn`.
pub fn idle_compaction_mode(settings: &Value, instance_id: &str) -> String {
    let instance = settings
        .get("providerInstances")
        .and_then(|instances| instances.get(instance_id))
        .and_then(|instance| instance.get("config"))
        .and_then(|config| config.get("idleCompaction"))
        .and_then(Value::as_str);
    if let Some(mode) = instance
        && mode != "default"
    {
        return mode.to_string();
    }
    if let Some(mode) = settings.get("idleCompaction").and_then(Value::as_str) {
        return mode.to_string();
    }
    match settings.get("compactIdleThreads") {
        Some(Value::String(mode)) => mode.clone(),
        Some(Value::Bool(true)) => "beforeCacheExpires".to_string(),
        _ => "onReturn".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn instance_override_wins_unless_default() {
        let settings = json!({
            "idleCompaction": "off",
            "providerInstances": {
                "claudeAgent": { "config": { "idleCompaction": "beforeCacheExpires" } },
                "claudeAgent_work": { "config": { "idleCompaction": "default" } },
            },
        });
        assert_eq!(
            idle_compaction_mode(&settings, "claudeAgent"),
            "beforeCacheExpires"
        );
        assert_eq!(idle_compaction_mode(&settings, "claudeAgent_work"), "off");
        assert_eq!(
            idle_compaction_mode(&Value::Null, "claudeAgent"),
            "onReturn"
        );
        assert_eq!(
            idle_compaction_mode(&json!({ "compactIdleThreads": true }), "claudeAgent"),
            "beforeCacheExpires"
        );
    }

    #[test]
    fn claude_instance_ids() {
        assert_eq!(
            claude_instance_id(ProviderKind::ClaudeCode, "claude-code"),
            Some("claudeAgent")
        );
        assert_eq!(
            claude_instance_id(ProviderKind::Acp, "claudeAgent_work"),
            Some("claudeAgent_work")
        );
        assert_eq!(claude_instance_id(ProviderKind::Acp, "gemini"), None);
    }
}
