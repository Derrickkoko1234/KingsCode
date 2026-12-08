//! `html_render`: stores a self-contained HTML document as a thread-scoped blob and returns an
//! `htmlRender` reference so KingsCode's `HtmlRenderFrame` renders it inline in the thread.

use kingscode_core::CoreStore;
use serde_json::{Value, json};
use tracing::warn;

use super::html_render_bootstrap::inject_html_render_bootstrap;
use super::{ToolContext, ToolResult, ToolSpec, required_text};

/// Maximum length of the rendered view title in Unicode scalar values.
/// Matches `HTML_RENDER_MAX_TITLE_LENGTH` in `@t3tools/shared/htmlRender`.
const MAX_TITLE_CHARS: usize = 200;
/// Maximum HTML payload size in bytes (192 KiB), so an escaped page still fits in one MCP request
/// (`MAX_REQUEST_BYTES`, 256 KiB).
const MAX_HTML_BYTES: usize = 192 * 1024;
/// Minimum clamped frame height in pixels.
/// Matches `HTML_RENDER_MIN_HEIGHT` in `@t3tools/shared/htmlRender`.
const MIN_HEIGHT_PX: u32 = 80;
/// Maximum clamped frame height in pixels.
/// Matches `HTML_RENDER_MAX_HEIGHT` in `@t3tools/shared/htmlRender`.
const MAX_HEIGHT_PX: u32 = 2_000;
/// Default frame height in pixels when `height` is omitted.
const DEFAULT_HEIGHT_PX: u32 = 420;
/// Blob kind recorded for rendered HTML pages.
const HTML_RENDER_BLOB_KIND: &str = "html_render";
/// MIME type recorded for rendered HTML blobs.
const HTML_RENDER_MIME_TYPE: &str = "text/html; charset=utf-8";

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![ToolSpec {
        name: "html_render",
        description: "Render a self-contained HTML visual (diagram, chart, table, or interactive preview) inline in this thread. External network requests are blocked by the frame sandbox; inline styles, inline scripts, SVG, Canvas, and data: images are supported.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "title": {
                    "type": "string",
                    "description": "Short title for the rendered HTML view (up to 200 characters).",
                    "maxLength": MAX_TITLE_CHARS,
                },
                "html": {
                    "type": "string",
                    "description": "Self-contained HTML document or fragment to render inline (up to 192 KiB). The page can style itself with the app's theme variables (for example var(--background), var(--foreground), var(--primary), var(--border)) and is sized to its content.",
                },
                "height": {
                    "type": "number",
                    "description": "Initial frame height in pixels (default 420, clamped to 80..=2000).",
                    "minimum": MIN_HEIGHT_PX,
                    "maximum": MAX_HEIGHT_PX,
                },
            },
            "required": ["title", "html"],
        }),
    }]
}

#[derive(Debug, PartialEq, Eq)]
struct HtmlRenderInput {
    title: String,
    html: String,
    height: u32,
}

fn parse_html(args: &Value) -> Result<String, String> {
    let raw = match args.get("html") {
        None | Some(Value::Null) => return Err("`html` is required".to_string()),
        Some(Value::String(text)) => text,
        Some(_) => return Err("`html` must be a string".to_string()),
    };
    if raw.trim().is_empty() {
        return Err("`html` must not be empty".to_string());
    }
    if raw.len() > MAX_HTML_BYTES {
        return Err(format!(
            "`html` exceeds the maximum size of {MAX_HTML_BYTES} bytes"
        ));
    }
    Ok(raw.clone())
}

fn clamp_height_f64(value: f64) -> u32 {
    let rounded = value.round();
    if rounded <= f64::from(MIN_HEIGHT_PX) {
        MIN_HEIGHT_PX
    } else if rounded >= f64::from(MAX_HEIGHT_PX) {
        MAX_HEIGHT_PX
    } else {
        // `rounded` is finite and strictly within (MIN_HEIGHT_PX, MAX_HEIGHT_PX).
        rounded as u32
    }
}

fn parse_height(args: &Value) -> Result<u32, String> {
    let value = match args.get("height") {
        None | Some(Value::Null) => return Ok(DEFAULT_HEIGHT_PX),
        Some(value) => value,
    };
    if let Some(int_val) = value.as_i64() {
        if int_val <= i64::from(MIN_HEIGHT_PX) {
            return Ok(MIN_HEIGHT_PX);
        }
        if int_val >= i64::from(MAX_HEIGHT_PX) {
            return Ok(MAX_HEIGHT_PX);
        }
        return match u32::try_from(int_val) {
            Ok(height) => Ok(height),
            Err(_) => Ok(DEFAULT_HEIGHT_PX),
        };
    }
    if let Some(uint_val) = value.as_u64() {
        if uint_val <= u64::from(MIN_HEIGHT_PX) {
            return Ok(MIN_HEIGHT_PX);
        }
        if uint_val >= u64::from(MAX_HEIGHT_PX) {
            return Ok(MAX_HEIGHT_PX);
        }
        return match u32::try_from(uint_val) {
            Ok(height) => Ok(height),
            Err(_) => Ok(DEFAULT_HEIGHT_PX),
        };
    }
    match value.as_f64() {
        Some(float_val) if float_val.is_finite() => Ok(clamp_height_f64(float_val)),
        _ => Err("`height` must be a number".to_string()),
    }
}

fn parse_input(args: &Value) -> Result<HtmlRenderInput, String> {
    let title = match required_text(args, "title", MAX_TITLE_CHARS) {
        Ok(title) => title,
        Err(message) => return Err(message),
    };
    let html = match parse_html(args) {
        Ok(html) => html,
        Err(message) => return Err(message),
    };
    let height = match parse_height(args) {
        Ok(height) => height,
        Err(message) => return Err(message),
    };
    Ok(HtmlRenderInput {
        title,
        html,
        height,
    })
}

async fn html_render_with_store(store: &CoreStore, thread_id: &str, args: &Value) -> ToolResult {
    let input = match parse_input(args) {
        Ok(input) => input,
        Err(message) => return ToolResult::Err(message),
    };
    let page = inject_html_render_bootstrap(&input.html);
    let record = match store
        .store_blob(
            Some(thread_id),
            HTML_RENDER_BLOB_KIND,
            HTML_RENDER_MIME_TYPE,
            page.as_bytes(),
        )
        .await
    {
        Ok(record) => record,
        Err(err) => {
            warn!(thread_id = %thread_id, error = %err, "failed to store html_render blob");
            return ToolResult::Err("KingsCode could not store the rendered HTML".to_string());
        }
    };
    ToolResult::Ok(json!({
        "htmlRender": {
            "attachmentId": record.id,
            "title": input.title,
            "height": input.height,
        }
    }))
}

pub(super) async fn html_render(ctx: &ToolContext, args: &Value) -> ToolResult {
    html_render_with_store(&ctx.state.store, &ctx.session.thread_id, args).await
}

#[cfg(test)]
mod tests {
    use kingscode_core::{CoreDb, CoreStore};
    use kingscode_protocol::{ProjectAddParams, ThreadCreateParams};
    use serde_json::{Value, json};
    use tempfile::tempdir;

    use super::{
        DEFAULT_HEIGHT_PX, HTML_RENDER_BLOB_KIND, HTML_RENDER_MIME_TYPE, HtmlRenderInput,
        MAX_HEIGHT_PX, MAX_HTML_BYTES, MAX_TITLE_CHARS, MIN_HEIGHT_PX, html_render_with_store,
        parse_input, specs,
    };
    use crate::mcp::tools::ToolResult;

    #[test]
    fn spec_declares_expected_name_and_required_fields() {
        let entries = specs();
        assert_eq!(entries.len(), 1);
        let Some(spec) = entries.first() else {
            panic!("expected html_render spec");
        };
        assert_eq!(spec.name, "html_render");
        assert_eq!(
            spec.input_schema.get("required"),
            Some(&json!(["title", "html"]))
        );
    }

    #[test]
    fn parse_input_validates_title_html_and_height() {
        let valid = parse_input(&json!({
            "title": "  System Architecture  ",
            "html": "<div>Hello</div>",
        }));
        assert_eq!(
            valid,
            Ok(HtmlRenderInput {
                title: "System Architecture".to_string(),
                html: "<div>Hello</div>".to_string(),
                height: DEFAULT_HEIGHT_PX,
            })
        );

        let oversized_title = "a".repeat(MAX_TITLE_CHARS + 1);
        let oversized_html = "x".repeat(MAX_HTML_BYTES + 1);
        for bad in [
            json!({ "html": "<p>hi</p>" }),
            json!({ "title": "   ", "html": "<p>hi</p>" }),
            json!({ "title": 123, "html": "<p>hi</p>" }),
            json!({ "title": oversized_title, "html": "<p>hi</p>" }),
            json!({ "title": "Chart" }),
            json!({ "title": "Chart", "html": "" }),
            json!({ "title": "Chart", "html": "   \n\t " }),
            json!({ "title": "Chart", "html": 42 }),
            json!({ "title": "Chart", "html": oversized_html }),
            json!({ "title": "Chart", "html": "<p>ok</p>", "height": "420" }),
            json!({ "title": "Chart", "html": "<p>ok</p>", "height": true }),
        ] {
            assert!(parse_input(&bad).is_err(), "expected error for {bad}");
        }

        // Exact boundary lengths are accepted.
        let exact_title = "t".repeat(MAX_TITLE_CHARS);
        let exact_html = "h".repeat(MAX_HTML_BYTES);
        assert!(
            parse_input(&json!({
                "title": exact_title,
                "html": exact_html,
            }))
            .is_ok()
        );
    }

    #[test]
    fn parse_input_clamps_and_rounds_height() {
        let cases: &[(Value, u32)] = &[
            (json!(null), DEFAULT_HEIGHT_PX),
            (json!(-50), MIN_HEIGHT_PX),
            (json!(0), MIN_HEIGHT_PX),
            (json!(79), MIN_HEIGHT_PX),
            (json!(80), MIN_HEIGHT_PX),
            (json!(420), 420),
            (json!(420.4), 420),
            (json!(420.6), 421),
            (json!(2000), MAX_HEIGHT_PX),
            (json!(2001), MAX_HEIGHT_PX),
            (json!(999_999_999_999_u64), MAX_HEIGHT_PX),
            (json!(1e20), MAX_HEIGHT_PX),
            (json!(-1e20), MIN_HEIGHT_PX),
        ];
        for (raw_height, expected) in cases {
            let parsed = parse_input(&json!({
                "title": "Chart",
                "html": "<svg></svg>",
                "height": raw_height,
            }));
            match parsed {
                Ok(input) => assert_eq!(
                    input.height, *expected,
                    "height mismatch for input {raw_height}"
                ),
                Err(err) => panic!("unexpected error for height {raw_height}: {err}"),
            }
        }
    }

    #[tokio::test]
    async fn stores_thread_scoped_blob_and_returns_html_render_reference() {
        let data_dir = match tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("data tempdir failed: {err}"),
        };
        let project_dir = match tempdir() {
            Ok(dir) => dir,
            Err(err) => panic!("project tempdir failed: {err}"),
        };
        let db = match CoreDb::open(data_dir.path()).await {
            Ok(db) => db,
            Err(err) => panic!("open db failed: {err}"),
        };
        let store = CoreStore::new(db);
        let project = match store
            .add_project(ProjectAddParams {
                id: None,
                root_path: project_dir.path().to_string_lossy().into_owned(),
                name: Some("test-project".to_string()),
                setup_script: None,
            })
            .await
        {
            Ok(project) => project,
            Err(err) => panic!("add_project failed: {err}"),
        };
        let thread = match store
            .create_thread(
                ThreadCreateParams {
                    id: None,
                    project_id: project.id,
                    title: Some("HTML render test".to_string()),
                    provider: None,
                    provider_agent_id: None,
                    model: None,
                    workspace_mode: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    branch: None,
                    base_ref: None,
                    worktree_path: None,
                    start_from_origin: None,
                    initial_message: None,
                    worktree_submodules: None,
                },
                "claude-code",
            )
            .await
        {
            Ok(thread) => thread,
            Err(err) => panic!("create_thread failed: {err}"),
        };

        let html = "<!doctype html><html><body><h1>Architecture → v2</h1></body></html>";
        let result = html_render_with_store(
            &store,
            &thread.id,
            &json!({
                "title": "  Architecture Diagram  ",
                "html": html,
                "height": 640,
            }),
        )
        .await;

        let payload = match result {
            ToolResult::Ok(value) | ToolResult::OkWithImages { value, .. } => value,
            ToolResult::Err(err) => panic!("expected Ok result, got Err({err})"),
        };
        let Some(html_render) = payload.get("htmlRender") else {
            panic!("missing htmlRender object in payload: {payload}");
        };
        let Some(attachment_id) = html_render.get("attachmentId").and_then(Value::as_str) else {
            panic!("missing attachmentId in payload: {payload}");
        };
        assert!(!attachment_id.is_empty());
        assert_eq!(
            html_render.get("title"),
            Some(&json!("Architecture Diagram"))
        );
        assert_eq!(html_render.get("height"), Some(&json!(640)));

        let (record, stored_bytes) = match store.read_blob_bytes(attachment_id).await {
            Ok(data) => data,
            Err(err) => panic!("read_blob_bytes failed: {err}"),
        };
        assert_eq!(record.thread_id.as_deref(), Some(thread.id.as_str()));
        assert_eq!(record.kind, HTML_RENDER_BLOB_KIND);
        assert_eq!(record.mime_type, HTML_RENDER_MIME_TYPE);
        let Ok(stored) = String::from_utf8(stored_bytes) else {
            panic!("stored page is not UTF-8");
        };
        assert!(stored.starts_with("<!doctype html><html><head><meta charset=\"utf-8\">"));
        assert!(stored.contains("<style id=\"t3-theme\">"));
        assert!(stored.ends_with("<body><h1>Architecture → v2</h1></body></html>"));

        // Deleting the thread cleans up the thread-scoped blob.
        if let Err(err) = store.delete_thread(&thread.id).await {
            panic!("delete_thread failed: {err}");
        }
        assert!(store.get_blob(attachment_id).await.is_err());
    }
}
