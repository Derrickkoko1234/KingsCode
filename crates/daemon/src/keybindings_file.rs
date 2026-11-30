//! Mirrors the keybindings stored in SQLite to `<data_dir>/keybindings.json`, so Settings →
//! Keybindings can open it in an editor, and imports the file back when someone edits it.
//!
//! The file and the database agree after every save from the UI, so a difference seen on read
//! is an edit made in the file.

use std::path::{Path, PathBuf};

use kingscode_core::CoreStore;
use serde_json::Value;
use tracing::warn;

/// The keybindings file the UI reports as `keybindingsConfigPath`.
pub fn keybindings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("keybindings.json")
}

/// What the file holds, when it holds a JSON array of rules.
pub fn parse_rules(text: &str) -> Option<Vec<Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(rules)) => Some(rules),
        _ => None,
    }
}

/// Writes the rules through a temporary file, so an editor never reads half a file.
pub fn write_rules(data_dir: &Path, rules: &[Value]) {
    let path = keybindings_path(data_dir);
    let text = match serde_json::to_string_pretty(rules) {
        Ok(text) => format!("{text}\n"),
        Err(err) => {
            warn!(error = %err, "could not serialize keybindings");
            return;
        }
    };
    let temp = data_dir.join("keybindings.json.tmp");
    let written = std::fs::create_dir_all(data_dir)
        .and_then(|()| std::fs::write(&temp, text))
        .and_then(|()| std::fs::rename(&temp, &path));
    if let Err(err) = written {
        warn!(path = %path.display(), error = %err, "could not write keybindings.json");
    }
}

/// The stored rules, after importing edits made in the file. A missing file is created; a file
/// that is not a JSON array is left for the user to fix and the stored rules stay in effect.
pub async fn sync_rules(
    store: &CoreStore,
    data_dir: &Path,
) -> Result<Vec<Value>, kingscode_core::CoreError> {
    let stored = match store.get_keybindings().await {
        Ok(rules) => rules,
        Err(err) => return Err(err),
    };
    let path = keybindings_path(data_dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            write_rules(data_dir, &stored);
            return Ok(stored);
        }
    };
    let Some(edited) = parse_rules(&text) else {
        warn!(path = %path.display(), "keybindings.json is not a JSON array; keeping the saved keybindings");
        return Ok(stored);
    };
    if edited == stored {
        return Ok(stored);
    }
    let saved = match store.set_keybindings(&edited).await {
        Ok(rules) => rules,
        Err(err) => return Err(err),
    };
    // The store may normalize or trim the rules; the file shows what is in effect.
    if saved != edited {
        write_rules(data_dir, &saved);
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_only_rule_arrays() {
        assert_eq!(
            parse_rules(r#"[{"key":"mod+k","command":"commandPalette.toggle"}]"#),
            Some(vec![
                json!({"key":"mod+k","command":"commandPalette.toggle"})
            ])
        );
        assert_eq!(parse_rules("[]"), Some(Vec::new()));
        assert_eq!(parse_rules(r#"{"key":"mod+k"}"#), None);
        assert_eq!(parse_rules("[{"), None);
    }

    #[test]
    fn writes_a_readable_file() {
        let dir = std::env::temp_dir().join(format!("kc-keybindings-{}", std::process::id()));
        let rules = vec![json!({"key":"mod+j","command":"terminal.toggle"})];
        write_rules(&dir, &rules);
        let text = std::fs::read_to_string(keybindings_path(&dir));
        assert!(matches!(text.as_deref().map(parse_rules), Ok(Some(ref read)) if *read == rules));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
