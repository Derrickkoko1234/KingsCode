//! The models and session options each agent offers, for the orchestration tools, and the check
//! that a requested model and options are ones the agent offers before a thread starts on them.
//!
//! An ACP agent ignores a model or option value it does not offer, and the turn then runs on the
//! account's default without any error. So `delegate_task` and `thread_launch` refuse such values
//! up front, naming the real choices, and `orchestrator_capabilities` lists those choices so the
//! caller can pick an id instead of guessing one from a model's display name.
//!
//! Claude Code passes the model to its CLI, which also takes full model ids that are not in its
//! picker, so an unlisted model is passed through unchanged for it.

use std::sync::Arc;
use std::time::Duration;

use kingscode_protocol::{
    AgentConfigOption, AgentConfigValue, AgentProbe, AppSettings, ProviderKind,
};
use serde_json::{Map, Value, json};

use crate::DaemonState;

/// How long one agent may take to report its choices. Probes are cached, so this is only spent
/// the first time an agent is asked about (or after its settings or sign-in change).
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_OPTIONS: usize = 16;
const MAX_OPTION_CHARS: usize = 200;

/// The model and session option values to start a thread with, already checked against what the
/// agent offers.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    pub model: Option<String>,
    pub config_values: Vec<AgentConfigValue>,
}

/// The JSON schema of the `options` argument.
pub(super) fn options_schema() -> Value {
    json!({
        "type": "object",
        "maxProperties": MAX_OPTIONS,
        "additionalProperties": { "type": "string", "maxLength": MAX_OPTION_CHARS },
        "description": "Session options to start with, as option id to value from `orchestrator_capabilities` (for example {\"reasoning_effort\": \"high\"}). `effort` names the reasoning option of any agent.",
    })
}

/// What `agent_id` reports it offers (cached after the first call).
///
/// # Errors
/// Fails when the agent is unknown or disabled, its handshake fails, or it takes too long.
pub(super) async fn probe(state: &Arc<DaemonState>, agent_id: &str) -> Result<AgentProbe, String> {
    match tokio::time::timeout(PROBE_TIMEOUT, state.agent_manager.probe(agent_id, false)).await {
        Err(_) => Err("the agent took too long to report its models".to_string()),
        Ok(Err(err)) => Err(err.to_string()),
        Ok(Ok(probe)) => match probe.error {
            Some(error) => Err(error),
            None => Ok(probe),
        },
    }
}

/// Checks a requested `model` and `options` for a new thread on `agent_id` (see [`resolve`]).
/// Nothing is asked of the agent when neither is given.
///
/// # Errors
/// Fails when the agent does not offer them, or when it cannot be asked what it offers (except on
/// Claude Code, where the request is passed through unchecked).
pub(super) async fn check(
    state: &Arc<DaemonState>,
    settings: &AppSettings,
    agent_id: &str,
    model: Option<&str>,
    options: &[(String, String)],
) -> Result<Selection, String> {
    if model.is_none() && options.is_empty() {
        return Ok(Selection::default());
    }
    let provider = settings
        .acp_agents
        .iter()
        .find(|agent| agent.id == agent_id)
        .map_or(ProviderKind::Acp, |agent| agent.provider);
    match probe(state, agent_id).await {
        Ok(probe) => resolve(provider, agent_id, &probe, model, options),
        Err(_) if provider == ProviderKind::ClaudeCode => Ok(Selection {
            model: model.map(str::to_string),
            config_values: options
                .iter()
                .map(|(config_id, value)| AgentConfigValue {
                    config_id: config_id.clone(),
                    value: value.clone(),
                })
                .collect(),
        }),
        Err(error) => Err(format!(
            "Could not check the model and options against what `{agent_id}` offers: {error}"
        )),
    }
}

/// The `models`, `currentModel`, and `options` fields `orchestrator_capabilities` reports for an
/// agent. A model lists its own `options` when they differ from the agent-wide ones.
pub(super) fn describe(probe: &AgentProbe) -> Map<String, Value> {
    let model_option = model_option(&probe.config_options);
    let models: Vec<Value> = match model_option {
        Some(option) => option
            .choices
            .iter()
            .map(|choice| {
                let mut model = Map::new();
                model.insert("id".to_string(), json!(choice.value));
                model.insert("name".to_string(), json!(choice.name));
                if let Some(description) = &choice.description {
                    model.insert("description".to_string(), json!(description));
                }
                if let Some(options) = probe.model_config_options.get(&choice.value) {
                    model.insert("options".to_string(), describe_options(options));
                }
                Value::Object(model)
            })
            .collect(),
        None => Vec::new(),
    };
    let mut out = Map::new();
    out.insert("models".to_string(), Value::Array(models));
    out.insert(
        "currentModel".to_string(),
        json!(model_option.and_then(|option| option.current_value.clone())),
    );
    out.insert(
        "options".to_string(),
        describe_options(&probe.config_options),
    );
    out
}

fn describe_options(options: &[AgentConfigOption]) -> Value {
    Value::Array(
        options
            .iter()
            .filter(|option| !is_model_option(option))
            .map(|option| {
                json!({
                    "id": option.id,
                    "name": option.name,
                    "category": option.category,
                    "default": option.current_value,
                    "values": option
                        .choices
                        .iter()
                        .map(|choice| choice.value.clone())
                        .collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

/// `values` as the option id to value object the tools report back.
pub(super) fn options_json(values: &[AgentConfigValue]) -> Value {
    Value::Object(
        values
            .iter()
            .map(|value| (value.config_id.clone(), json!(value.value)))
            .collect(),
    )
}

/// Reads the optional `options` argument: an object of option id (or category, such as
/// `thought_level`, or `effort`) to the value to use.
///
/// # Errors
/// Fails when `options` is not an object of strings, or is too large.
pub(super) fn parse_options_arg(value: Option<&Value>) -> Result<Vec<(String, String)>, String> {
    let map = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(map)) => map,
        Some(_) => return Err("`options` must be an object of option id to value".to_string()),
    };
    if map.len() > MAX_OPTIONS {
        return Err(format!("`options` may set at most {MAX_OPTIONS} options"));
    }
    let mut out = Vec::with_capacity(map.len());
    for (key, value) in map {
        if key.chars().count() > MAX_OPTION_CHARS {
            return Err("an `options` key is too long".to_string());
        }
        let Some(text) = value.as_str() else {
            return Err(format!("`options.{key}` must be a string"));
        };
        let text = text.trim();
        if text.is_empty() {
            return Err(format!("`options.{key}` is empty"));
        }
        if text.chars().count() > MAX_OPTION_CHARS {
            return Err(format!("`options.{key}` is too long"));
        }
        out.push((key.trim().to_string(), text.to_string()));
    }
    Ok(out)
}

/// Checks `model` and `options` against what the agent reported in `probe` and returns the exact
/// values to send. A model may be named by its id or display name, ignoring case; option keys may
/// be an option's id, name, or category, and values its value or name.
///
/// # Errors
/// Fails, listing the real choices, when the agent does not offer the model (except on Claude
/// Code, see the module docs) or an option or option value.
pub(super) fn resolve(
    provider: ProviderKind,
    agent_id: &str,
    probe: &AgentProbe,
    model: Option<&str>,
    options: &[(String, String)],
) -> Result<Selection, String> {
    let model_option = model_option(&probe.config_options);
    let model = match model {
        None => None,
        Some(requested) => match resolve_model(provider, agent_id, model_option, requested) {
            Ok(model) => Some(model),
            Err(error) => return Err(error),
        },
    };

    // Options are those of the model that will run: the requested one, or the agent's default.
    let running_model = match &model {
        Some(model) => Some(model.clone()),
        None => model_option.and_then(|option| option.current_value.clone()),
    };
    let available: &[AgentConfigOption] = match running_model
        .as_deref()
        .and_then(|model| probe.model_config_options.get(model))
    {
        Some(model_options) => model_options,
        None => &probe.config_options,
    };
    let mut config_values: Vec<AgentConfigValue> = Vec::with_capacity(options.len());
    for (key, value) in options {
        let Some(option) = find_option(available, key) else {
            return Err(unknown_option(agent_id, key, available));
        };
        let Some(choice) = find_choice(option, value) else {
            let for_model = match &running_model {
                Some(model) => format!(" for model `{model}`"),
                None => String::new(),
            };
            return Err(format!(
                "`{value}` is not a value of `{agent_id}`'s `{}` option{for_model}; choose one of: {}",
                option.id,
                list_choices(option)
            ));
        };
        if config_values
            .iter()
            .any(|existing| existing.config_id == option.id)
        {
            return Err(format!("`options` sets `{}` more than once", option.id));
        }
        config_values.push(AgentConfigValue {
            config_id: option.id.clone(),
            value: choice,
        });
    }
    Ok(Selection {
        model,
        config_values,
    })
}

fn resolve_model(
    provider: ProviderKind,
    agent_id: &str,
    model_option: Option<&AgentConfigOption>,
    requested: &str,
) -> Result<String, String> {
    let lenient = provider == ProviderKind::ClaudeCode;
    let Some(option) = model_option else {
        if lenient {
            return Ok(requested.to_string());
        }
        return Err(format!(
            "`{agent_id}` does not let a thread pick its model; leave `model` out"
        ));
    };
    if let Some(value) = find_choice(option, requested) {
        return Ok(value);
    }
    if lenient {
        return Ok(requested.to_string());
    }
    Err(format!(
        "`{requested}` is not a model `{agent_id}` offers; use one of these ids: {}",
        list_choices(option)
    ))
}

fn unknown_option(agent_id: &str, key: &str, available: &[AgentConfigOption]) -> String {
    let ids: Vec<&str> = available
        .iter()
        .filter(|option| !is_model_option(option))
        .map(|option| option.id.as_str())
        .collect();
    if ids.is_empty() {
        format!("`{agent_id}` has no options to set")
    } else {
        format!(
            "`{agent_id}` has no option `{key}`; it offers: {}",
            ids.join(", ")
        )
    }
}

fn model_option(options: &[AgentConfigOption]) -> Option<&AgentConfigOption> {
    options.iter().find(|option| is_model_option(option))
}

fn is_model_option(option: &AgentConfigOption) -> bool {
    option.category.as_deref() == Some("model")
}

/// The non-model option `key` names: its id, then its name or category, ignoring case. `effort`
/// and `reasoning` also name the `thought_level` option.
fn find_option<'a>(options: &'a [AgentConfigOption], key: &str) -> Option<&'a AgentConfigOption> {
    if let Some(exact) = options
        .iter()
        .find(|option| !is_model_option(option) && option.id == key)
    {
        return Some(exact);
    }
    let alias_category = match key.to_ascii_lowercase().as_str() {
        "effort" | "reasoning" | "reasoning_effort" | "reasoningeffort" | "thinking" => {
            Some("thought_level")
        }
        _ => None,
    };
    unique(options.iter().filter(|option| {
        !is_model_option(option)
            && (option.id.eq_ignore_ascii_case(key)
                || option.name.eq_ignore_ascii_case(key)
                || option.category.as_deref().is_some_and(|category| {
                    category.eq_ignore_ascii_case(key) || Some(category) == alias_category
                }))
    }))
}

/// The value of `option`'s choice `requested` names: its value, then its name, ignoring case.
fn find_choice(option: &AgentConfigOption, requested: &str) -> Option<String> {
    let requested = requested.trim();
    if let Some(exact) = option
        .choices
        .iter()
        .find(|choice| choice.value == requested)
    {
        return Some(exact.value.clone());
    }
    unique(option.choices.iter().filter(|choice| {
        choice.value.eq_ignore_ascii_case(requested) || choice.name.eq_ignore_ascii_case(requested)
    }))
    .map(|choice| choice.value.clone())
}

/// The only item, or `None` when there are none or several.
fn unique<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let first = items.next();
    match items.next() {
        Some(_) => None,
        None => first,
    }
}

fn list_choices(option: &AgentConfigOption) -> String {
    option
        .choices
        .iter()
        .map(|choice| {
            if choice.name == choice.value {
                format!("`{}`", choice.value)
            } else {
                format!("`{}` ({})", choice.value, choice.name)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use kingscode_protocol::{AgentAuthState, AgentConfigChoice};

    use super::*;

    fn option(
        id: &str,
        category: &str,
        current: &str,
        choices: &[(&str, &str)],
    ) -> AgentConfigOption {
        AgentConfigOption {
            id: id.to_string(),
            name: id.to_string(),
            description: None,
            category: Some(category.to_string()),
            current_value: Some(current.to_string()),
            choices: choices
                .iter()
                .map(|(value, name)| AgentConfigChoice {
                    value: value.to_string(),
                    name: name.to_string(),
                    description: None,
                })
                .collect(),
        }
    }

    fn codex_probe() -> AgentProbe {
        AgentProbe {
            agent_id: "codex-acp".to_string(),
            probed_at_ms: 0,
            agent_name: None,
            agent_version: None,
            config_options: vec![
                option(
                    "model",
                    "model",
                    "gpt-6-luna",
                    &[("gpt-6-luna", "GPT-6 Luna"), ("gpt-6.2-sol", "GPT Sol 6.2")],
                ),
                option(
                    "reasoning_effort",
                    "thought_level",
                    "medium",
                    &[("low", "Low"), ("medium", "Medium"), ("high", "High")],
                ),
            ],
            model_config_options: BTreeMap::from([(
                "gpt-6-luna".to_string(),
                vec![option(
                    "reasoning_effort",
                    "thought_level",
                    "low",
                    &[("low", "Low"), ("medium", "Medium")],
                )],
            )]),
            slash_commands: Vec::new(),
            auth_state: AgentAuthState::Authenticated,
            account: None,
            auth_methods: Vec::new(),
            can_logout: false,
            error: None,
            usage_limits: None,
        }
    }

    fn opts(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect()
    }

    fn selection(model: &str, values: &[(&str, &str)]) -> Result<Selection, String> {
        Ok(Selection {
            model: Some(model.to_string()),
            config_values: values
                .iter()
                .map(|(config_id, value)| AgentConfigValue {
                    config_id: config_id.to_string(),
                    value: value.to_string(),
                })
                .collect(),
        })
    }

    fn error_text(result: Result<Selection, String>) -> String {
        match result {
            Ok(selection) => panic!("expected an error, got {selection:?}"),
            Err(error) => error,
        }
    }

    #[test]
    fn model_is_matched_by_id_or_display_name() {
        let probe = codex_probe();
        for requested in ["gpt-6.2-sol", "GPT-6.2-SOL", "gpt sol 6.2"] {
            assert_eq!(
                resolve(ProviderKind::Acp, "codex-acp", &probe, Some(requested), &[]),
                selection("gpt-6.2-sol", &[]),
                "{requested}"
            );
        }
    }

    #[test]
    fn unoffered_model_is_refused_with_the_real_ids() {
        let err = error_text(resolve(
            ProviderKind::Acp,
            "codex-acp",
            &codex_probe(),
            Some("gpt-6.2-sol/high"),
            &[],
        ));
        assert!(err.contains("`gpt-6.2-sol/high` is not a model"), "{err}");
        assert!(err.contains("`gpt-6.2-sol` (GPT Sol 6.2)"), "{err}");
    }

    #[test]
    fn claude_code_passes_unlisted_models_through() {
        assert_eq!(
            resolve(
                ProviderKind::ClaudeCode,
                "claude-code",
                &codex_probe(),
                Some("claude-opus-5-5"),
                &[],
            ),
            selection("claude-opus-5-5", &[])
        );
    }

    #[test]
    fn effort_is_checked_against_the_model_that_runs() {
        let probe = codex_probe();
        assert_eq!(
            resolve(
                ProviderKind::Acp,
                "codex-acp",
                &probe,
                Some("gpt-6.2-sol"),
                &opts(&[("effort", "High")]),
            ),
            selection("gpt-6.2-sol", &[("reasoning_effort", "high")])
        );

        // The default model, gpt-6-luna, has its own options without `high`.
        let err = error_text(resolve(
            ProviderKind::Acp,
            "codex-acp",
            &probe,
            None,
            &opts(&[("reasoning_effort", "high")]),
        ));
        assert!(err.contains("for model `gpt-6-luna`"), "{err}");
        assert!(err.contains("`low` (Low), `medium` (Medium)"), "{err}");
    }

    #[test]
    fn unknown_or_repeated_options_are_refused() {
        let probe = codex_probe();
        assert_eq!(
            resolve(
                ProviderKind::Acp,
                "codex-acp",
                &probe,
                Some("gpt-6.2-sol"),
                &opts(&[("speed", "fast")]),
            ),
            Err("`codex-acp` has no option `speed`; it offers: reasoning_effort".to_string())
        );
        assert_eq!(
            resolve(
                ProviderKind::Acp,
                "codex-acp",
                &probe,
                Some("gpt-6.2-sol"),
                &opts(&[("effort", "high"), ("reasoning_effort", "low")]),
            ),
            Err("`options` sets `reasoning_effort` more than once".to_string())
        );
    }

    #[test]
    fn options_arg_must_be_an_object_of_strings() {
        assert_eq!(parse_options_arg(None), Ok(Vec::new()));
        assert_eq!(parse_options_arg(Some(&json!(null))), Ok(Vec::new()));
        assert_eq!(
            parse_options_arg(Some(&json!({ "effort": "high" }))),
            Ok(opts(&[("effort", "high")]))
        );
        assert!(parse_options_arg(Some(&json!("high"))).is_err());
        assert!(parse_options_arg(Some(&json!({ "effort": 3 }))).is_err());
        assert!(parse_options_arg(Some(&json!({ "effort": " " }))).is_err());
    }

    #[test]
    fn describe_lists_models_with_their_own_options() {
        let described = Value::Object(describe(&codex_probe()));
        assert_eq!(described.get("currentModel"), Some(&json!("gpt-6-luna")));
        assert_eq!(
            described.get("models"),
            Some(&json!([
                {
                    "id": "gpt-6-luna",
                    "name": "GPT-6 Luna",
                    "options": [{
                        "id": "reasoning_effort",
                        "name": "reasoning_effort",
                        "category": "thought_level",
                        "default": "low",
                        "values": ["low", "medium"],
                    }],
                },
                { "id": "gpt-6.2-sol", "name": "GPT Sol 6.2" },
            ]))
        );
        assert_eq!(
            described.get("options"),
            Some(&json!([{
                "id": "reasoning_effort",
                "name": "reasoning_effort",
                "category": "thought_level",
                "default": "medium",
                "values": ["low", "medium", "high"],
            }]))
        );
    }
}
