//! Picks up environment changes made while KingsCode runs on Windows.
//!
//! Windows has no login shell to ask (see `capture_login_env`): the app's own environment is a
//! copy taken when it started, so an agent installed afterwards (its folder added to the user's
//! `Path`) or a variable the user removed stayed invisible until a restart, even after Refresh.
//! Windows keeps the real values in the registry, so each capture reads them again and applies
//! what changed there since launch. Variables the registry did not change keep the values
//! KingsCode was started with, which may deliberately differ (a launch from a terminal).

use std::collections::BTreeMap;
#[cfg(windows)]
use std::sync::OnceLock;

/// One `REG_SZ` or `REG_EXPAND_SZ` value from an environment key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegistryVar {
    pub(crate) name: String,
    pub(crate) value: String,
    /// `REG_EXPAND_SZ`: `%NAME%` references are expanded, as Windows does at sign-in.
    pub(crate) expand: bool,
}

/// The variables of the machine (`HKLM`) and user (`HKCU`) environment keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RegistryEnv {
    pub(crate) machine: Vec<RegistryVar>,
    pub(crate) user: Vec<RegistryVar>,
}

/// The registry environment as it was when KingsCode started.
#[cfg(windows)]
static LAUNCH_REGISTRY_ENV: OnceLock<RegistryEnv> = OnceLock::new();

/// Records the registry environment at launch, which later captures compare against. Call it
/// once at startup, before the user can change anything; later calls do nothing.
#[cfg(windows)]
pub(crate) fn remember_launch_registry_env() {
    let _ = LAUNCH_REGISTRY_ENV.get_or_init(read_registry_env);
}

/// Applies to `env` (the app's own environment) what changed in the registry since launch.
#[cfg(windows)]
pub(crate) fn apply_registry_changes(env: &mut BTreeMap<String, String>) {
    let launch = LAUNCH_REGISTRY_ENV.get_or_init(read_registry_env);
    let now = read_registry_env();
    apply_changes(env, launch, &now);
}

#[cfg(windows)]
fn read_registry_env() -> RegistryEnv {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    RegistryEnv {
        machine: read_key(
            &RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        user: read_key(&RegKey::predef(HKEY_CURRENT_USER), "Environment"),
    }
}

/// The string values of `root\path`, or none when the key cannot be read.
#[cfg(windows)]
fn read_key(root: &winreg::RegKey, path: &str) -> Vec<RegistryVar> {
    use winreg::enums::RegType;
    use winreg::types::FromRegValue;

    let key = match root.open_subkey(path) {
        Ok(key) => key,
        Err(err) => {
            tracing::debug!(path, error = %err, "could not open registry environment key");
            return Vec::new();
        }
    };
    let mut vars = Vec::new();
    for item in key.enum_values() {
        let Ok((name, value)) = item else {
            continue;
        };
        let expand = match value.vtype {
            RegType::REG_SZ => false,
            RegType::REG_EXPAND_SZ => true,
            _ => continue,
        };
        let Ok(text) = String::from_reg_value(&value) else {
            continue;
        };
        vars.push(RegistryVar {
            name,
            value: text,
            expand,
        });
    }
    vars
}

/// The environment the registry defines, keyed by upper-cased name with the name as written:
/// user values replace machine values, except `Path`, which is the machine `Path` followed by
/// the user's, as Windows builds it at sign-in. `base` resolves `%NAME%` references.
fn effective_env(
    registry: &RegistryEnv,
    base: &BTreeMap<String, String>,
) -> BTreeMap<String, (String, String)> {
    let mut merged: BTreeMap<String, (String, String)> = BTreeMap::new();
    for var in registry.machine.iter().chain(&registry.user) {
        let value = if var.expand {
            expand_references(&var.value, base)
        } else {
            var.value.clone()
        };
        let key = var.name.to_ascii_uppercase();
        let combined = match merged.get(&key) {
            Some((_, machine_path)) if key == "PATH" && !machine_path.is_empty() => {
                if value.is_empty() {
                    machine_path.clone()
                } else {
                    format!("{machine_path};{value}")
                }
            }
            _ => value,
        };
        merged.insert(key, (var.name.clone(), combined));
    }
    merged
}

/// Replaces `%NAME%` with `NAME`'s value in `vars` (names compared case-insensitively),
/// leaving unknown references as they are, like Windows does.
fn expand_references(value: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        let (before, from_percent) = rest.split_at(start);
        out.push_str(before);
        let after_percent = match from_percent.get(1..) {
            Some(tail) => tail,
            None => "",
        };
        let Some(end) = after_percent.find('%') else {
            out.push_str(from_percent);
            return out;
        };
        let (name, from_closing) = after_percent.split_at(end);
        match lookup(vars, name).filter(|_| !name.is_empty()) {
            Some(found) => out.push_str(found),
            None => {
                out.push('%');
                out.push_str(name);
                out.push('%');
            }
        }
        rest = match from_closing.get(1..) {
            Some(tail) => tail,
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// `name`'s value in `vars`, compared case-insensitively as Windows does.
fn lookup<'a>(vars: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    vars.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The key in `env` that names `name`, whatever its case.
fn existing_key(env: &BTreeMap<String, String>, name: &str) -> Option<String> {
    env.keys()
        .find(|key| key.eq_ignore_ascii_case(name))
        .cloned()
}

/// Applies to `env` what changed between the `launch` and `now` registry environments:
/// new and changed variables take the registry's value, deleted ones are removed, and `Path`
/// gains the folders added and loses the folders removed, keeping the rest of `env`'s `Path`.
fn apply_changes(env: &mut BTreeMap<String, String>, launch: &RegistryEnv, now: &RegistryEnv) {
    if launch == now {
        return;
    }
    let base = env.clone();
    let before = effective_env(launch, &base);
    let after = effective_env(now, &base);

    let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
    keys.sort();
    keys.dedup();
    for key in keys {
        let old = before.get(key);
        let new = after.get(key);
        if old.map(|(_, value)| value) == new.map(|(_, value)| value) {
            continue;
        }
        if key == "PATH" {
            let old_path = old.map_or("", |(_, value)| value.as_str());
            let new_path = new.map_or("", |(_, value)| value.as_str());
            apply_path_change(env, old_path, new_path);
            continue;
        }
        match new {
            Some((name, value)) => {
                let target = match existing_key(env, name) {
                    Some(key) => key,
                    None => name.clone(),
                };
                env.insert(target, value.clone());
            }
            None => {
                if let Some(target) = old.and_then(|(name, _)| existing_key(env, name)) {
                    env.remove(&target);
                }
            }
        }
    }
}

fn path_entries(path: &str) -> Vec<&str> {
    path.split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .collect()
}

fn same_dir(a: &str, b: &str) -> bool {
    a.trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.trim_end_matches(['\\', '/']))
}

/// Drops from `env`'s `Path` the folders `old_path` had and `new_path` lacks, and adds the
/// folders `new_path` added. Each added folder goes right before the next folder that
/// follows it in `new_path` and is already in `env`'s `Path`, so one put first to override
/// an older tool still wins; with no such folder it goes at the end.
fn apply_path_change(env: &mut BTreeMap<String, String>, old_path: &str, new_path: &str) {
    let old_entries = path_entries(old_path);
    let new_entries = path_entries(new_path);
    let removed: Vec<&str> = old_entries
        .iter()
        .filter(|entry| !new_entries.iter().any(|kept| same_dir(kept, entry)))
        .copied()
        .collect();

    let target = match existing_key(env, "PATH") {
        Some(key) => key,
        None => "PATH".to_string(),
    };
    let current = match env.get(&target) {
        Some(path) => path.clone(),
        None => String::new(),
    };
    let mut entries: Vec<String> = path_entries(&current)
        .into_iter()
        .filter(|entry| !removed.iter().any(|gone| same_dir(gone, entry)))
        .map(str::to_string)
        .collect();
    // Walk the new registry `Path` from the end, remembering the nearest later folder that
    // is in `entries`: an added folder goes right before it.
    let mut next_present: Option<&str> = None;
    for entry in new_entries.iter().rev().copied() {
        if entries.iter().any(|existing| same_dir(existing, entry)) {
            next_present = Some(entry);
            continue;
        }
        if old_entries.iter().any(|had| same_dir(had, entry)) {
            // The registry already had it at launch; the launching terminal dropped it.
            continue;
        }
        let before = next_present.and_then(|anchor| {
            entries
                .iter()
                .position(|existing| same_dir(existing, anchor))
        });
        match before {
            Some(index) => entries.insert(index, entry.to_string()),
            None => entries.push(entry.to_string()),
        }
        next_present = Some(entry);
    }
    env.insert(target, entries.join(";"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(name: &str, value: &str) -> RegistryVar {
        RegistryVar {
            name: name.to_string(),
            value: value.to_string(),
            expand: false,
        }
    }

    fn expandable(name: &str, value: &str) -> RegistryVar {
        RegistryVar {
            expand: true,
            ..var(name, value)
        }
    }

    fn env_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn deleted_user_variables_are_removed() {
        let launch = RegistryEnv {
            machine: Vec::new(),
            user: vec![
                var("ANTHROPIC_BASE_URL", "https://proxy.example"),
                var("KEEP", "1"),
            ],
        };
        let now = RegistryEnv {
            machine: Vec::new(),
            user: vec![var("KEEP", "1")],
        };
        let mut env = env_of(&[
            ("ANTHROPIC_BASE_URL", "https://proxy.example"),
            ("KEEP", "1"),
        ]);
        apply_changes(&mut env, &launch, &now);
        assert_eq!(env, env_of(&[("KEEP", "1")]));
    }

    #[test]
    fn new_and_changed_variables_take_the_registry_value() {
        let launch = RegistryEnv {
            machine: Vec::new(),
            user: vec![var("Changed", "old")],
        };
        let now = RegistryEnv {
            machine: Vec::new(),
            user: vec![var("Changed", "new"), var("ADDED", "yes")],
        };
        // The app's copy spells the name differently; the update lands on it.
        let mut env = env_of(&[("CHANGED", "old")]);
        apply_changes(&mut env, &launch, &now);
        assert_eq!(env, env_of(&[("ADDED", "yes"), ("CHANGED", "new")]));
    }

    #[test]
    fn variables_the_registry_did_not_change_keep_their_launch_values() {
        let registry = RegistryEnv {
            machine: Vec::new(),
            user: vec![var("TOOL_HOME", r"C:\tools")],
        };
        let mut now = registry.clone();
        now.user.push(var("OTHER", "x"));
        // Launched from a terminal that overrode TOOL_HOME.
        let mut env = env_of(&[("TOOL_HOME", r"D:\custom")]);
        apply_changes(&mut env, &registry, &now);
        assert_eq!(env, env_of(&[("OTHER", "x"), ("TOOL_HOME", r"D:\custom")]));
    }

    #[test]
    fn path_gains_new_folders_and_keeps_launch_only_ones() {
        let launch = RegistryEnv {
            machine: vec![expandable("Path", r"%SystemRoot%\system32")],
            user: vec![expandable("Path", r"%USERPROFILE%\AppData\Roaming\npm")],
        };
        let now = RegistryEnv {
            machine: vec![expandable("Path", r"%SystemRoot%\system32")],
            user: vec![expandable(
                "Path",
                r"%USERPROFILE%\AppData\Roaming\npm;%USERPROFILE%\.opencode\bin",
            )],
        };
        let mut env = env_of(&[
            (
                "PATH",
                r"C:\venv\Scripts;C:\Windows\system32;C:\Users\me\AppData\Roaming\npm",
            ),
            ("SystemRoot", r"C:\Windows"),
            ("USERPROFILE", r"C:\Users\me"),
        ]);
        apply_changes(&mut env, &launch, &now);
        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some(
                r"C:\venv\Scripts;C:\Windows\system32;C:\Users\me\AppData\Roaming\npm;C:\Users\me\.opencode\bin"
            )
        );
    }

    #[test]
    fn path_folders_added_first_go_ahead_of_the_ones_they_override() {
        let launch = RegistryEnv {
            machine: vec![var("Path", r"C:\Windows\system32")],
            user: vec![var("Path", r"C:\npm;C:\Python311")],
        };
        let now = RegistryEnv {
            machine: vec![var("Path", r"C:\Windows\system32")],
            user: vec![var(
                "Path",
                r"C:\Python313;C:\Python313\Scripts;C:\npm;C:\Python311",
            )],
        };
        let mut env = env_of(&[(
            "Path",
            r"C:\venv\Scripts;C:\Windows\system32;C:\npm;C:\Python311",
        )]);
        apply_changes(&mut env, &launch, &now);
        assert_eq!(
            env,
            env_of(&[(
                "Path",
                r"C:\venv\Scripts;C:\Windows\system32;C:\Python313;C:\Python313\Scripts;C:\npm;C:\Python311",
            )])
        );
    }

    #[test]
    fn path_loses_folders_removed_from_the_registry() {
        let launch = RegistryEnv {
            machine: vec![var("Path", r"C:\Windows\system32")],
            user: vec![var("Path", r"C:\old\bin\;C:\keep")],
        };
        let now = RegistryEnv {
            machine: vec![var("Path", r"C:\Windows\system32")],
            user: vec![var("Path", r"C:\keep")],
        };
        let mut env = env_of(&[("Path", r"C:\Windows\system32;C:\OLD\bin;C:\keep")]);
        apply_changes(&mut env, &launch, &now);
        assert_eq!(env, env_of(&[("Path", r"C:\Windows\system32;C:\keep")]));
    }

    #[test]
    fn unchanged_registry_leaves_the_environment_alone() {
        let registry = RegistryEnv {
            machine: vec![var("Path", r"C:\a")],
            user: vec![var("X", "1")],
        };
        let mut env = env_of(&[("PATH", r"C:\b"), ("X", "2")]);
        apply_changes(&mut env, &registry, &registry.clone());
        assert_eq!(env, env_of(&[("PATH", r"C:\b"), ("X", "2")]));
    }

    #[test]
    fn expands_known_references_and_keeps_unknown_ones() {
        let vars = env_of(&[("USERPROFILE", r"C:\Users\me")]);
        assert_eq!(
            expand_references(r"%userprofile%\bin;%MISSING%\x;50% off", &vars),
            r"C:\Users\me\bin;%MISSING%\x;50% off"
        );
        assert_eq!(expand_references("%%", &vars), "%%");
    }
}
