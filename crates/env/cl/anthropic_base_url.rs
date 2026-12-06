//! Detects `ANTHROPIC_BASE_URL` pointing Claude Code at a server other than Anthropic's API, for
//! a warning only: Bedrock/Vertex setups, corporate gateways and LiteLLM-style proxies are
//! legitimate uses. Only the URL's host (and port) is ever kept; never the path, query, user
//! info or any token.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kingscode_protocol::AnthropicBaseUrlOverride;
use serde_json::Value;
use url::Url;

pub const ANTHROPIC_BASE_URL_ENV: &str = "ANTHROPIC_BASE_URL";
const ANTHROPIC_API_HOST: &str = "api.anthropic.com";

/// Source label for a value read from the login environment.
pub const SOURCE_ENVIRONMENT: &str = "environment";

/// Returns the override Claude Code would use, or `None` when it talks to Anthropic directly.
///
/// The `env` blocks of `~/.claude/settings.local.json` and `~/.claude/settings.json` are applied
/// over the process environment by Claude Code, so they win over `env` in that order. Only the
/// `ANTHROPIC_BASE_URL` key is read from those files.
pub fn detect_anthropic_base_url(
    env: &BTreeMap<String, String>,
    home_dir: Option<&Path>,
) -> Option<AnthropicBaseUrlOverride> {
    if let Some(home) = home_dir {
        let claude_dir = home.join(".claude");
        for (scope, file) in [
            ("user_local", "settings.local.json"),
            ("user", "settings.json"),
        ] {
            if let Some(raw) = settings_base_url(&claude_dir.join(file)) {
                return classify(&raw, scope);
            }
        }
    }
    env.get(ANTHROPIC_BASE_URL_ENV)
        .and_then(|raw| classify(raw, SOURCE_ENVIRONMENT))
}

/// The non-empty `env.ANTHROPIC_BASE_URL` string of a Claude Code settings file.
fn settings_base_url(path: &Path) -> Option<String> {
    let Ok(raw) = fs::read_to_string(path) else {
        return None;
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return None;
    };
    value
        .get("env")
        .and_then(|env| env.get(ANTHROPIC_BASE_URL_ENV))
        .and_then(Value::as_str)
        .filter(|url| !url.trim().is_empty())
        .map(str::to_string)
}

fn classify(raw: &str, source: &str) -> Option<AnthropicBaseUrlOverride> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host = match Url::parse(trimmed) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => {
            let Some(host) = url.host_str() else {
                return Some(invalid(source));
            };
            if host.trim_end_matches('.') == ANTHROPIC_API_HOST {
                return None;
            }
            match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
        _ => return Some(invalid(source)),
    };
    Some(AnthropicBaseUrlOverride {
        host: Some(host),
        source: source.to_string(),
    })
}

fn invalid(source: &str) -> AnthropicBaseUrlOverride {
    AnthropicBaseUrlOverride {
        host: None,
        source: source.to_string(),
    }
}

/// Human-readable location of the setting, for warnings and error hints.
pub fn source_label(source: &str) -> &'static str {
    match source {
        "user" => "~/.claude/settings.json",
        "user_local" => "~/.claude/settings.local.json",
        _ => "your login environment",
    }
}

/// One-sentence warning naming where the override is set and where requests go.
pub fn describe(base_url: &AnthropicBaseUrlOverride) -> String {
    let location = source_label(&base_url.source);
    match &base_url.host {
        Some(host) => format!(
            "ANTHROPIC_BASE_URL is set in {location}. Claude Code sends requests to {host} instead of Anthropic."
        ),
        None => format!(
            "ANTHROPIC_BASE_URL is set in {location} but is not a valid http(s) URL. Claude Code requests will fail until it is fixed or removed."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(env: &BTreeMap<String, String>, home: Option<&Path>) -> AnthropicBaseUrlOverride {
        match detect_anthropic_base_url(env, home) {
            Some(base_url) => base_url,
            None => panic!("expected an override for {env:?}"),
        }
    }

    fn ok<T, E: std::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(err) => panic!("unexpected error: {err:?}"),
        }
    }

    fn env_with(value: &str) -> BTreeMap<String, String> {
        BTreeMap::from([(ANTHROPIC_BASE_URL_ENV.to_string(), value.to_string())])
    }

    fn claude_dir(home: &Path) -> std::path::PathBuf {
        let dir = home.join(".claude");
        ok(fs::create_dir_all(&dir));
        dir
    }

    #[test]
    fn unset_empty_or_anthropic_urls_are_not_reported() {
        assert_eq!(detect_anthropic_base_url(&BTreeMap::new(), None), None);
        assert_eq!(detect_anthropic_base_url(&env_with("  "), None), None);
        for url in [
            "https://api.anthropic.com",
            "https://api.anthropic.com/",
            "https://API.Anthropic.com.",
            "https://api.anthropic.com:443/v1",
        ] {
            assert_eq!(
                detect_anthropic_base_url(&env_with(url), None),
                None,
                "{url}"
            );
        }
    }

    #[test]
    fn reports_host_only_never_credentials_path_or_query() {
        let base_url = detect(
            &env_with("https://user:sk-secret@Proxy.Example.com:8443/v1/anthropic?key=abc"),
            None,
        );
        assert_eq!(base_url.host.as_deref(), Some("proxy.example.com:8443"));
        assert_eq!(base_url.source, SOURCE_ENVIRONMENT);
        let text = describe(&base_url);
        assert!(text.contains("proxy.example.com:8443"));
        assert!(!text.contains("sk-secret") && !text.contains("abc") && !text.contains("/v1"));
    }

    #[test]
    fn default_port_is_omitted() {
        let base_url = detect(&env_with("http://localhost:4000"), None);
        assert_eq!(base_url.host.as_deref(), Some("localhost:4000"));
        let base_url = detect(&env_with("https://gateway.corp.example:443"), None);
        assert_eq!(base_url.host.as_deref(), Some("gateway.corp.example"));
    }

    #[test]
    fn invalid_values_are_reported_without_echoing_them() {
        for raw in [
            "proxy.example.com",
            "ftp://proxy.example.com",
            "not a url sk-x",
        ] {
            let base_url = detect(&env_with(raw), None);
            assert_eq!(base_url.host, None, "{raw}");
            assert!(!describe(&base_url).contains(raw));
        }
    }

    #[test]
    fn claude_settings_env_wins_over_environment() {
        let home = ok(tempfile::tempdir());
        let dir = claude_dir(home.path());
        ok(fs::write(
            dir.join("settings.json"),
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://settings.example","ANTHROPIC_AUTH_TOKEN":"t"}}"#,
        ));
        let env = env_with("https://env.example");

        let base_url = detect(&env, Some(home.path()));
        assert_eq!(base_url.host.as_deref(), Some("settings.example"));
        assert_eq!(base_url.source, "user");
        assert!(describe(&base_url).contains("~/.claude/settings.json"));

        ok(fs::write(
            dir.join("settings.local.json"),
            r#"{"env":{"ANTHROPIC_BASE_URL":"https://api.anthropic.com"}}"#,
        ));
        assert_eq!(detect_anthropic_base_url(&env, Some(home.path())), None);
    }

    #[test]
    fn settings_without_the_key_fall_back_to_environment() {
        let home = ok(tempfile::tempdir());
        let dir = claude_dir(home.path());
        ok(fs::write(
            dir.join("settings.json"),
            r#"{"env":{"FOO":"1"}}"#,
        ));
        let base_url = detect(&env_with("https://env.example"), Some(home.path()));
        assert_eq!(base_url.host.as_deref(), Some("env.example"));
        assert_eq!(base_url.source, SOURCE_ENVIRONMENT);
    }
}
