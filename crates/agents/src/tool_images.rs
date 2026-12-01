//! Images returned by tools (screenshots, image files the agent read, MCP image results).
//!
//! Claude Code's `tool_result` content and ACP's `tool_call` / `tool_call_update` content carry
//! images as inline base64. Events must stay small, so each image is validated, decoded and
//! written to the thread's blob store before the event commits; the event keeps only a
//! `ToolOutputImageRef`, and the base64 is stripped from any raw output kept beside it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kingscode_core::CoreStore;
use kingscode_protocol::ToolOutputImageRef;
use serde_json::Value;
use tracing::warn;

/// Most images kept per tool call event; matches `MAX_TOOL_OUTPUT_IMAGES` in the web UI, whose
/// asset index counts at most this many images.
pub(crate) const MAX_TOOL_OUTPUT_IMAGES: usize = 8;
/// Largest decoded image kept. Bigger ones are skipped rather than stored.
pub(crate) const MAX_TOOL_OUTPUT_IMAGE_BYTES: usize = 20 * 1024 * 1024;
/// Raster types only: SVG can carry script, so it is never stored or served inline.
const ALLOWED_IMAGE_MIME_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/// Blob kind recorded for stored images.
const TOOL_OUTPUT_IMAGE_BLOB_KIND: &str = "tool_output_image";
/// How deep nested `content` arrays (MCP results inside tool results) are searched.
const MAX_CONTENT_NESTING: usize = 6;
/// How deep a raw output is walked when stripping image data.
const MAX_STRIP_DEPTH: usize = 32;

/// A validated, decoded image waiting to be stored.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DecodedImage {
    pub(crate) mime_type: String,
    pub(crate) bytes: Vec<u8>,
}

/// What `collect_tool_images` found: images to store and a note for each one it dropped.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ToolImages {
    pub(crate) images: Vec<DecodedImage>,
    pub(crate) skipped: Vec<String>,
}

impl ToolImages {
    pub(crate) fn is_empty(&self) -> bool {
        self.images.is_empty() && self.skipped.is_empty()
    }
}

/// Images that were stored, plus notes about the ones that were not.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StoredToolImages {
    pub(crate) refs: Vec<ToolOutputImageRef>,
    pub(crate) notes: Vec<String>,
}

/// The image blocks of a tool result: Claude's `{type:"image", source:{type:"base64",
/// media_type, data}}` or ACP/MCP's `{type:"image", data, mimeType}`, found at the top level,
/// inside ACP's `{type:"content", content:{...}}` wrappers and inside nested `content` arrays.
pub(crate) fn collect_tool_images(content: &Value) -> ToolImages {
    collect_with_limits(content, MAX_TOOL_OUTPUT_IMAGES, MAX_TOOL_OUTPUT_IMAGE_BYTES)
}

/// The images of an ACP `tool_call` / `tool_call_update`: its `content` entries, or the
/// MCP-style `rawOutput` when the agent put them only there.
pub(crate) fn collect_acp_update_images(update: &Value) -> ToolImages {
    let from_content = match update.get("content") {
        Some(content) => collect_tool_images(content),
        None => ToolImages::default(),
    };
    if !from_content.is_empty() {
        return from_content;
    }
    match update.get("rawOutput") {
        Some(raw_output) => collect_tool_images(raw_output),
        None => from_content,
    }
}

fn collect_with_limits(content: &Value, max_images: usize, max_bytes: usize) -> ToolImages {
    let mut blocks = Vec::new();
    find_image_blocks(content, 0, &mut blocks);
    let mut found = ToolImages::default();
    let mut over_limit = 0usize;
    for block in blocks {
        if found.images.len() >= max_images {
            over_limit += 1;
            continue;
        }
        match decode_image_block(block, max_bytes) {
            Ok(image) => found.images.push(image),
            Err(reason) => found.skipped.push(format!("[image skipped: {reason}]")),
        }
    }
    if over_limit > 0 {
        found.skipped.push(format!(
            "[{over_limit} more image(s) skipped: at most {max_images} images are shown per tool call]"
        ));
    }
    found
}

fn find_image_blocks<'a>(value: &'a Value, depth: usize, out: &mut Vec<&'a Value>) {
    if depth > MAX_CONTENT_NESTING {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                find_image_blocks(item, depth + 1, out);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("image") {
                out.push(value);
            } else if let Some(inner) = map.get("content") {
                find_image_blocks(inner, depth + 1, out);
            }
        }
        _ => {}
    }
}

/// `(mime type, base64 data)` of an image block in either shape.
fn image_block_parts(block: &Value) -> (Option<&str>, Option<&str>) {
    if let Some(source) = block.get("source").filter(|source| source.is_object()) {
        return (
            source.get("media_type").and_then(Value::as_str),
            source.get("data").and_then(Value::as_str),
        );
    }
    (
        block.get("mimeType").and_then(Value::as_str),
        block.get("data").and_then(Value::as_str),
    )
}

fn decode_image_block(block: &Value, max_bytes: usize) -> Result<DecodedImage, String> {
    let (mime, data) = image_block_parts(block);
    let mime_type = match mime {
        Some(mime) => normalized_mime(mime),
        None => return Err("it has no image type".to_string()),
    };
    if !ALLOWED_IMAGE_MIME_TYPES.contains(&mime_type.as_str()) {
        return Err(format!("{mime_type} is not a supported image type"));
    }
    let Some(data) = data else {
        return Err("it has no inline data".to_string());
    };
    // Base64 is 4 characters per 3 bytes: refuse oversized data before decoding it.
    if data.len() / 4 * 3 > max_bytes {
        return Err(format!("larger than {} MB", max_bytes / (1024 * 1024)));
    }
    let bytes = match STANDARD.decode(data) {
        Ok(bytes) => bytes,
        Err(_) => return Err("it is not valid base64".to_string()),
    };
    if bytes.len() > max_bytes {
        return Err(format!("larger than {} MB", max_bytes / (1024 * 1024)));
    }
    if bytes.is_empty() {
        return Err("it is empty".to_string());
    }
    Ok(DecodedImage { mime_type, bytes })
}

fn normalized_mime(raw: &str) -> String {
    let base = match raw.split(';').next() {
        Some(base) => base,
        None => raw,
    };
    base.trim().to_ascii_lowercase()
}

/// Removes the base64 from every image block in `value` (a raw output kept on an event),
/// leaving `{type:"image", mimeType | source.media_type, dataOmitted:true}`.
pub(crate) fn strip_image_data(value: &mut Value) {
    strip_image_data_at(value, 0);
}

fn strip_image_data_at(value: &mut Value, depth: usize) {
    if depth > MAX_STRIP_DEPTH {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                strip_image_data_at(item, depth + 1);
            }
        }
        Value::Object(map) => {
            if map.get("type").and_then(Value::as_str) == Some("image") {
                map.remove("data");
                if let Some(Value::Object(source)) = map.get_mut("source") {
                    source.remove("data");
                }
                map.insert("dataOmitted".to_string(), Value::Bool(true));
                return;
            }
            for child in map.values_mut() {
                strip_image_data_at(child, depth + 1);
            }
        }
        _ => {}
    }
}

/// Writes each image to the thread's blob store (atomically, before the event that references
/// it commits). An image that cannot be saved is dropped with a note; the turn carries on.
pub(crate) async fn store_tool_images(
    store: &CoreStore,
    thread_id: &str,
    found: ToolImages,
) -> StoredToolImages {
    let mut stored = StoredToolImages {
        refs: Vec::with_capacity(found.images.len()),
        notes: found.skipped,
    };
    for image in found.images {
        let byte_size = match u64::try_from(image.bytes.len()) {
            Ok(size) => size,
            Err(_) => continue,
        };
        match store
            .store_blob(
                Some(thread_id),
                TOOL_OUTPUT_IMAGE_BLOB_KIND,
                &image.mime_type,
                &image.bytes,
            )
            .await
        {
            Ok(record) => stored.refs.push(ToolOutputImageRef {
                blob_id: record.id,
                mime_type: image.mime_type,
                byte_size,
            }),
            Err(err) => {
                warn!(thread_id = %thread_id, error = %err, "failed to store tool output image");
                stored
                    .notes
                    .push("[image skipped: it could not be saved]".to_string());
            }
        }
    }
    stored
}

/// `output` with the skip notes appended, so a dropped image is visible in the call's output.
pub(crate) fn output_with_notes(output: Option<String>, notes: &[String]) -> Option<String> {
    if notes.is_empty() {
        return output;
    }
    let notes = notes.join("\n");
    match output {
        Some(text) if !text.is_empty() => Some(format!("{text}\n{notes}")),
        _ => Some(notes),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DecodedImage, MAX_TOOL_OUTPUT_IMAGES, collect_acp_update_images, collect_tool_images,
        collect_with_limits, output_with_notes, strip_image_data,
    };
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::{Value, json};

    fn png_base64() -> String {
        STANDARD.encode(b"\x89PNG\r\n\x1a\nfake-png-body")
    }

    #[test]
    fn collects_claude_image_blocks_and_ignores_text() {
        let content = json!([
            {"type": "text", "text": "Took a screenshot"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png_base64()}},
        ]);
        let found = collect_tool_images(&content);
        assert!(found.skipped.is_empty());
        assert_eq!(
            found.images,
            vec![DecodedImage {
                mime_type: "image/png".to_string(),
                bytes: b"\x89PNG\r\n\x1a\nfake-png-body".to_vec(),
            }]
        );
    }

    #[test]
    fn collects_acp_content_wrappers_and_mcp_style_blocks() {
        let content = json!([
            {"type": "content", "content": {"type": "text", "text": "ignored"}},
            {"type": "content", "content": {"type": "image", "mimeType": "image/jpeg", "data": png_base64(), "uri": "file:///x.jpg"}},
            {"type": "image", "mimeType": "IMAGE/WEBP; charset=binary", "data": png_base64()},
        ]);
        let found = collect_tool_images(&content);
        assert!(found.skipped.is_empty());
        let mimes: Vec<&str> = found.images.iter().map(|i| i.mime_type.as_str()).collect();
        assert_eq!(mimes, vec!["image/jpeg", "image/webp"]);
    }

    #[test]
    fn acp_update_images_come_from_content_or_else_raw_output() {
        let image = json!({"type": "image", "mimeType": "image/png", "data": png_base64()});
        let in_content = json!({
            "content": [{"type": "content", "content": image.clone()}],
            "rawOutput": {"content": [image.clone(), image.clone()]},
        });
        assert_eq!(collect_acp_update_images(&in_content).images.len(), 1);
        let only_raw = json!({"content": [], "rawOutput": {"content": [image.clone(), image]}});
        assert_eq!(collect_acp_update_images(&only_raw).images.len(), 2);
        assert!(collect_acp_update_images(&json!({"status": "completed"})).is_empty());
    }

    #[test]
    fn collects_images_in_nested_mcp_content_arrays() {
        let content = json!([{
            "type": "tool_result",
            "content": [
                {"type": "text", "text": "page"},
                {"content": [{"type": "image", "source": {"type": "base64", "media_type": "image/gif", "data": png_base64()}}]},
            ]
        }]);
        let found = collect_tool_images(&content);
        let mimes: Vec<&str> = found.images.iter().map(|i| i.mime_type.as_str()).collect();
        assert_eq!(mimes, vec!["image/gif"]);
    }

    #[test]
    fn skips_images_beyond_the_size_limit_with_a_note() {
        let one_mb = 1024 * 1024;
        let big = STANDARD.encode(vec![7u8; one_mb + 1]);
        let content = json!([{"type": "image", "mimeType": "image/png", "data": big}]);
        let found = collect_with_limits(&content, 8, one_mb);
        assert!(found.images.is_empty());
        assert_eq!(found.skipped, vec!["[image skipped: larger than 1 MB]"]);
        let roomier = collect_with_limits(&content, 8, 2 * one_mb);
        assert_eq!(roomier.images.len(), 1);
    }

    #[test]
    fn skips_svg_and_other_disallowed_types() {
        let content = json!([
            {"type": "image", "mimeType": "image/svg+xml", "data": STANDARD.encode(b"<svg onload=alert(1)/>")},
            {"type": "image", "source": {"type": "base64", "media_type": "text/html", "data": png_base64()}},
            {"type": "image", "data": png_base64()},
        ]);
        let found = collect_tool_images(&content);
        assert!(found.images.is_empty());
        assert_eq!(
            found.skipped,
            vec![
                "[image skipped: image/svg+xml is not a supported image type]",
                "[image skipped: text/html is not a supported image type]",
                "[image skipped: it has no image type]",
            ]
        );
    }

    #[test]
    fn skips_invalid_base64_missing_data_and_empty_images() {
        let content = json!([
            {"type": "image", "mimeType": "image/png", "data": "!!!not base64!!!"},
            {"type": "image", "mimeType": "image/png", "uri": "file:///only-a-uri.png"},
            {"type": "image", "mimeType": "image/png", "data": ""},
        ]);
        let found = collect_tool_images(&content);
        assert!(found.images.is_empty());
        assert_eq!(found.skipped.len(), 3);
    }

    #[test]
    fn keeps_the_first_images_and_notes_the_rest_when_there_are_too_many() {
        let blocks: Vec<Value> = (0..MAX_TOOL_OUTPUT_IMAGES + 2)
            .map(|_| json!({"type": "image", "mimeType": "image/png", "data": png_base64()}))
            .collect();
        let found = collect_tool_images(&Value::Array(blocks));
        assert_eq!(found.images.len(), MAX_TOOL_OUTPUT_IMAGES);
        assert_eq!(
            found.skipped,
            vec!["[2 more image(s) skipped: at most 8 images are shown per tool call]"]
        );
    }

    #[test]
    fn strips_base64_from_raw_outputs_in_both_shapes() {
        let mut raw = json!({
            "isError": false,
            "content": [
                {"type": "text", "text": "kept"},
                {"type": "image", "mimeType": "image/png", "data": png_base64()},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png_base64()}},
            ],
        });
        strip_image_data(&mut raw);
        assert_eq!(
            raw,
            json!({
                "isError": false,
                "content": [
                    {"type": "text", "text": "kept"},
                    {"type": "image", "mimeType": "image/png", "dataOmitted": true},
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png"}, "dataOmitted": true},
                ],
            })
        );
    }

    #[test]
    fn appends_skip_notes_to_the_output_text() {
        let notes = vec!["[image skipped: it is empty]".to_string()];
        assert_eq!(output_with_notes(None, &[]), None);
        assert_eq!(
            output_with_notes(Some("text".to_string()), &notes),
            Some("text\n[image skipped: it is empty]".to_string())
        );
        assert_eq!(
            output_with_notes(None, &notes),
            Some("[image skipped: it is empty]".to_string())
        );
    }
}
