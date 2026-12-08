//! Prunes a raw CDP `Accessibility.getFullAXTree` node list into a compact,
//! token-efficient accessibility tree with suggested Playwright-style locators.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

const MAX_AX_NODES: usize = 400;
const MAX_TEXT_CHARS: usize = 200;
const MAX_DEPTH: usize = 24;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn ax_value_str<'a>(node: &'a Value, field: &str) -> Option<&'a str> {
    node.get(field)
        .and_then(|v| v.get("value"))
        .and_then(Value::as_str)
}

fn is_structural_wrapper_role(role: &str) -> bool {
    matches!(
        role,
        "none"
            | "presentation"
            | "generic"
            | "InlineTextBox"
            | "LineBreak"
            | "LayoutTable"
            | "LayoutTableRow"
            | "LayoutTableCell"
            | "Paragraph"
            | "Section"
            | "Div"
    )
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "checkbox"
            | "radio"
            | "combobox"
            | "listbox"
            | "option"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "tab"
            | "switch"
            | "slider"
            | "spinbutton"
            | "treeitem"
    )
}

fn escape_locator_name(name: &str) -> String {
    name.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Builds a compact JSON accessibility tree from CDP's `Accessibility.getFullAXTree` `nodes` array.
pub fn build_accessibility_tree(nodes: &[Value]) -> Value {
    let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(nodes.len());
    let mut child_ids_seen: HashSet<&str> = HashSet::new();

    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, node);
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            for child in children {
                if let Some(cid) = child.as_str() {
                    child_ids_seen.insert(cid);
                }
            }
        }
    }

    let root_id = nodes
        .iter()
        .find_map(|node| {
            let Some(id) = node.get("nodeId").and_then(Value::as_str) else {
                return None;
            };
            if !child_ids_seen.contains(id) {
                Some(id)
            } else {
                None
            }
        })
        .or_else(|| {
            nodes
                .first()
                .and_then(|node| node.get("nodeId").and_then(Value::as_str))
        });

    let Some(root_id) = root_id else {
        return Value::Null;
    };

    let mut visited = HashSet::new();
    let mut emitted = 0usize;
    let built = visit_node(root_id, &by_id, &mut visited, &mut emitted, 0);
    match built.into_iter().next() {
        Some(root) => root,
        None => Value::Null,
    }
}

fn visit_node<'a>(
    node_id: &'a str,
    by_id: &HashMap<&'a str, &'a Value>,
    visited: &mut HashSet<&'a str>,
    emitted: &mut usize,
    depth: usize,
) -> Vec<Value> {
    if depth > MAX_DEPTH || *emitted >= MAX_AX_NODES || !visited.insert(node_id) {
        return Vec::new();
    }
    let Some(node) = by_id.get(node_id).copied() else {
        return Vec::new();
    };

    let ignored = match node.get("ignored").and_then(Value::as_bool) {
        Some(flag) => flag,
        None => false,
    };
    let role = match ax_value_str(node, "role") {
        Some(r) => r,
        None => "",
    };
    let name = match ax_value_str(node, "name") {
        Some(s) => truncate_chars(s, MAX_TEXT_CHARS),
        None => String::new(),
    };

    let mut children = Vec::new();
    if let Some(child_ids) = node.get("childIds").and_then(Value::as_array) {
        for child_val in child_ids {
            if *emitted >= MAX_AX_NODES {
                break;
            }
            if let Some(cid) = child_val.as_str() {
                children.extend(visit_node(cid, by_id, visited, emitted, depth + 1));
            }
        }
    }

    if ignored {
        return children;
    }

    // Flatten unlabeled structural wrappers to keep the tree concise.
    if (role.is_empty() || is_structural_wrapper_role(role)) && name.is_empty() {
        return children;
    }

    // Skip empty StaticText nodes.
    if role == "StaticText" && name.is_empty() {
        return children;
    }

    *emitted += 1;

    let mut obj = Map::new();
    obj.insert("role".to_string(), json!(role));
    if !name.is_empty() {
        obj.insert("name".to_string(), json!(name));
    }

    if let Some(val) = node.get("value").and_then(|v| v.get("value"))
        && !val.is_null()
    {
        match val.as_str() {
            Some(s) if !s.is_empty() => {
                obj.insert(
                    "value".to_string(),
                    json!(truncate_chars(s, MAX_TEXT_CHARS)),
                );
            }
            Some(_) => {}
            None => {
                obj.insert("value".to_string(), val.clone());
            }
        }
    }

    if let Some(props) = node.get("properties").and_then(Value::as_array) {
        for prop in props {
            let Some(prop_name) = prop.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(prop_val) = prop.get("value").and_then(|v| v.get("value")) else {
                continue;
            };
            match prop_name {
                "checked" | "disabled" | "expanded" | "selected" | "focused" | "required"
                | "readonly" | "invalid" => {
                    if prop_val.as_bool() == Some(true)
                        || prop_val
                            .as_str()
                            .is_some_and(|s| s != "false" && !s.is_empty())
                    {
                        obj.insert(prop_name.to_string(), prop_val.clone());
                    }
                }
                "level" => {
                    if let Some(level) = prop_val.as_i64() {
                        obj.insert("level".to_string(), json!(level));
                    }
                }
                "url" => {
                    if let Some(url) = prop_val.as_str()
                        && !url.is_empty()
                    {
                        obj.insert(
                            "url".to_string(),
                            json!(truncate_chars(url, MAX_TEXT_CHARS)),
                        );
                    }
                }
                _ => {}
            }
        }
    }

    if is_interactive_role(role) && !name.is_empty() {
        let escaped = escape_locator_name(&name);
        obj.insert(
            "locator".to_string(),
            json!(format!("role={role}[name=\"{escaped}\"]")),
        );
    }

    if !children.is_empty() {
        obj.insert("children".to_string(), Value::Array(children));
    }

    vec![Value::Object(obj)]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::build_accessibility_tree;

    #[test]
    fn prunes_ignored_wrappers_and_emits_locators() {
        let nodes = vec![
            json!({
                "nodeId": "1",
                "ignored": false,
                "role": { "value": "RootWebArea" },
                "name": { "value": "App" },
                "childIds": ["2"]
            }),
            json!({
                "nodeId": "2",
                "ignored": false,
                "role": { "value": "generic" },
                "childIds": ["3", "4"]
            }),
            json!({
                "nodeId": "3",
                "ignored": true,
                "role": { "value": "none" },
                "childIds": ["5"]
            }),
            json!({
                "nodeId": "4",
                "ignored": false,
                "role": { "value": "button" },
                "name": { "value": "Sign in" },
                "properties": [
                    { "name": "focused", "value": { "value": true } }
                ]
            }),
            json!({
                "nodeId": "5",
                "ignored": false,
                "role": { "value": "heading" },
                "name": { "value": "Welcome" },
                "properties": [
                    { "name": "level", "value": { "value": 1 } }
                ]
            }),
        ];

        let tree = build_accessibility_tree(&nodes);
        assert_eq!(tree.get("role"), Some(&json!("RootWebArea")));
        let children = tree.get("children").and_then(|v| v.as_array());
        assert_eq!(children.map(Vec::len), Some(2));
        let heading = children.and_then(|c| c.first());
        assert_eq!(heading.and_then(|h| h.get("role")), Some(&json!("heading")));
        assert_eq!(heading.and_then(|h| h.get("level")), Some(&json!(1)));
        let button = children.and_then(|c| c.get(1));
        assert_eq!(
            button.and_then(|b| b.get("locator")),
            Some(&json!("role=button[name=\"Sign in\"]"))
        );
        assert_eq!(button.and_then(|b| b.get("focused")), Some(&json!(true)));
    }
}
