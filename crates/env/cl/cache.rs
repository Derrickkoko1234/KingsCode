//! Secret-redacting environment cache persistence on disk.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kingscode_protocol::EnvHealth;
use serde::{Deserialize, Serialize};

const CACHE_FILE_NAME: &str = "env-cache.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedEnvPayload {
    pub login_shell: String,
    pub env: BTreeMap<String, String>,
    pub health: EnvHealth,
}

/// Returns true if an environment variable name may hold credentials or tokens
/// and must never be written to `env-cache.json` or diagnostic outputs.
pub fn is_secret_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    upper.contains("_KEY")
        || upper.contains("_TOKEN")
        || upper.contains("_SECRET")
        || upper.contains("_PASSWORD")
}

/// Returns a copy of `env_map` with sensitive credential keys removed.
pub fn redact_secrets_for_cache(env_map: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut sanitized = BTreeMap::new();
    for (key, value) in env_map {
        if !is_secret_env_key(key) {
            sanitized.insert(key.clone(), value.clone());
        }
    }
    sanitized
}

/// Loads the cached non-secret environment snapshot synchronously if present and valid.
pub fn load_cached_env(data_dir: &Path) -> Option<CachedEnvPayload> {
    let path = data_dir.join(CACHE_FILE_NAME);
    let Ok(raw) = fs::read_to_string(&path) else {
        return None;
    };
    let Ok(mut payload) = serde_json::from_str::<CachedEnvPayload>(&raw) else {
        return None;
    };
    payload.health.from_cache = true;
    Some(payload)
}

/// Saves the non-secret environment snapshot atomically with `0600` Unix permissions.
pub fn save_cached_env(
    data_dir: &Path,
    login_shell: &str,
    env_map: &BTreeMap<String, String>,
    health: &EnvHealth,
) -> Result<(), String> {
    if let Err(err) = ensure_secure_dir(data_dir) {
        return Err(err);
    }

    let mut cached_health = health.clone();
    // Per-agent variables often hold API keys; settings storage already keeps them.
    for agent in &mut cached_health.configured_agents {
        agent.env.clear();
    }

    let payload = CachedEnvPayload {
        login_shell: login_shell.to_string(),
        env: redact_secrets_for_cache(env_map),
        health: cached_health,
    };

    let serialized = match serde_json::to_string_pretty(&payload) {
        Ok(json) => json,
        Err(err) => return Err(format!("failed to serialize env cache: {err}")),
    };

    let final_path = data_dir.join(CACHE_FILE_NAME);
    let temp_path = data_dir.join(format!("{CACHE_FILE_NAME}.tmp"));
    if let Err(err) = fs::write(&temp_path, serialized) {
        return Err(format!("failed to write env cache temp file: {err}"));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = fs::set_permissions(&temp_path, fs::Permissions::from_mode(0o600)) {
            let _ = fs::remove_file(&temp_path);
            return Err(format!("failed to chmod env cache temp file: {err}"));
        }
    }

    if let Err(err) = fs::rename(&temp_path, &final_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("failed to commit env cache file: {err}"));
    }
    Ok(())
}

/// Creates `dir` if missing and applies `0700` permissions on Unix.
pub fn ensure_secure_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists()
        && let Err(err) = fs::create_dir_all(dir)
    {
        return Err(format!(
            "failed to create directory {}: {err}",
            dir.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = fs::set_permissions(dir, fs::Permissions::from_mode(0o700)) {
            return Err(format!(
                "failed to set 0700 permissions on {}: {err}",
                dir.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kingscode_protocol::{
        AcpAgentEnvVar, AppSettings, ClaudeSettingsSource, EnvHealth, ToolProbeStatus,
    };

    use super::{is_secret_env_key, load_cached_env, redact_secrets_for_cache, save_cached_env};

    fn dummy_probe(name: &str) -> ToolProbeStatus {
        ToolProbeStatus {
            name: name.to_string(),
            command: name.to_lowercase(),
            found: false,
            path: None,
            version: None,
            meets_minimum: false,
            error: None,
        }
    }

    #[test]
    fn redacts_keys_tokens_secrets_and_passwords_from_disk_cache() {
        assert!(is_secret_env_key("ANTHROPIC_API_KEY"));
        assert!(is_secret_env_key("github_token"));
        assert!(is_secret_env_key("MY_SECRET_VAL"));
        assert!(is_secret_env_key("SUDO_PASSWORD"));
        assert!(!is_secret_env_key("PATH"));
        assert!(!is_secret_env_key("HOME"));

        let mut env = BTreeMap::new();
        env.insert("PATH".to_string(), "/opt/homebrew/bin:/usr/bin".to_string());
        env.insert("ANTHROPIC_API_KEY".to_string(), "sk-ant-secret".to_string());
        env.insert("GH_TOKEN".to_string(), "ghp_secret".to_string());
        env.insert("DB_PASSWORD".to_string(), "hunter2".to_string());

        let redacted = redact_secrets_for_cache(&env);
        assert!(redacted.contains_key("PATH"));
        assert!(!redacted.contains_key("ANTHROPIC_API_KEY"));
        assert!(!redacted.contains_key("GH_TOKEN"));
        assert!(!redacted.contains_key("DB_PASSWORD"));

        let temp = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("failed to create tempdir: {err}"),
        };
        let health = EnvHealth {
            login_shell: "/bin/zsh".to_string(),
            from_cache: false,
            refreshed_at_ms: Some(1234),
            git: dummy_probe("git"),
            claude: dummy_probe("claude"),
            gh: dummy_probe("gh"),
            node: dummy_probe("node"),
            acp_agents: Vec::new(),
            configured_agents: {
                let mut agents = AppSettings::default().acp_agents;
                for agent in &mut agents {
                    agent.env.push(AcpAgentEnvVar {
                        name: "OPENAI_API_KEY".to_string(),
                        value: "sk-agent-secret".to_string(),
                    });
                }
                agents
            },
            anthropic_api_key_set: true,
            anthropic_base_url: None,
            warnings: Vec::new(),
            claude_settings_sources: vec![ClaudeSettingsSource {
                scope: "user".to_string(),
                path: "/home/me/.claude/settings.json".to_string(),
                exists: true,
                allow_rules: vec!["Bash(git status:*)".to_string()],
                deny_rules: Vec::new(),
                ask_rules: Vec::new(),
                hook_events: vec!["PreToolUse".to_string()],
            }],
        };

        if let Err(err) = save_cached_env(temp.path(), "/bin/zsh", &env, &health) {
            panic!("save_cached_env failed: {err}");
        }
        let disk_raw = match std::fs::read_to_string(temp.path().join("env-cache.json")) {
            Ok(raw) => raw,
            Err(err) => panic!("failed to read cache file: {err}"),
        };
        assert!(!disk_raw.contains("sk-ant-secret"));
        assert!(!disk_raw.contains("ghp_secret"));
        assert!(!disk_raw.contains("hunter2"));
        assert!(!disk_raw.contains("sk-agent-secret"));

        let Some(loaded) = load_cached_env(temp.path()) else {
            panic!("expected cached env payload to load");
        };
        assert!(loaded.health.from_cache);
        assert!(loaded.health.anthropic_api_key_set);
        assert_eq!(
            loaded.health.claude_settings_sources,
            health.claude_settings_sources
        );
    }
}
