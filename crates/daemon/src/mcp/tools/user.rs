//! `send_to_user`: shows the user a markdown message in the thread.
//!
//! The timeline renders the tool call's result text as the agent's own words, so there is
//! nothing to store here beyond the call itself.

use serde_json::{Value, json};

use super::{ToolResult, ToolSpec, required_text};

/// Longest message the timeline shows as the agent's words.
const MAX_MESSAGE_CHARS: usize = 4_000;

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "send_to_user",
        description: "Show the user a message in this thread right away, while you keep working. Use it for progress, findings or questions they should see. Markdown is supported.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "message": {
                    "type": "string",
                    "description": "Markdown to show the user (up to 4000 characters).",
                    "maxLength": MAX_MESSAGE_CHARS,
                },
            },
            "required": ["message"],
        }),
    }]
}

pub(super) fn send_to_user(args: &Value) -> ToolResult {
    match required_text(args, "message", MAX_MESSAGE_CHARS) {
        Ok(message) => ToolResult::Ok(json!({ "sentMessage": message, "delivered": true })),
        Err(message) => ToolResult::Err(message),
    }
}
