//! Static serving of the built web app (`apps/web/dist`) so phones and browsers can
//! open the daemon over plain HTTP with no separate hosting.
//!
//! The router here is mounted as the daemon's *last* fallback: every existing API, WebSocket,
//! MCP, webhook, OAuth, and well-known route wins, and reserved prefixes are never treated as
//! client routes. Files are read from a directory on disk (no embedding), requests are
//! sanitised and confined to that directory, and every response carries the browser security
//! headers the web app expects.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use sha2::{Digest, Sha256};

const INDEX_FILE: &str = "index.html";
const ASSETS_DIR: &str = "assets";
const IMMUTABLE_CACHE: &str = "public, max-age=31536000, immutable";
const NO_CACHE: &str = "no-cache";

/// Path prefixes owned by the daemon's own handlers. The static fallback never answers these,
/// even if a file with the same name exists in the web directory.
const RESERVED_PREFIXES: &[&str] = &[
    "/api/",
    "/ws",
    "/mcp",
    "/hooks/",
    "/.well-known/",
    "/oauth/",
];

/// Returns the bundled web directory next to the running executable: first `<exe dir>/web`,
/// then `<exe dir>/../share/kingscode/web`. Only directories that contain `index.html` count.
///
/// The executable path is resolved through symlinks first, because the installer links
/// `~/.local/bin/kingscode` to the real binary that sits next to `share/`.
pub fn resolve_default_web_dir() -> Option<PathBuf> {
    let Ok(exe) = std::env::current_exe() else {
        return None;
    };
    let exe = match std::fs::canonicalize(&exe) {
        Ok(resolved) => resolved,
        Err(_) => exe,
    };
    let Some(exe_dir) = exe.parent() else {
        return None;
    };
    [exe_dir.join("web"), exe_dir.join("../share/kingscode/web")]
        .into_iter()
        .find(|dir| has_index_html(dir.as_path()))
}

/// Returns true when `dir` contains a servable web app entry point.
pub fn has_index_html(dir: &Path) -> bool {
    dir.join(INDEX_FILE).is_file()
}

/// Builds the SPA-serving fallback service. Mount it with
/// [`axum::Router::fallback_service`] so it only sees requests no real route matched.
pub fn service(web_dir: PathBuf) -> Router {
    router(web_dir)
}

/// Builds the SPA-serving router. Mount it with [`axum::Router::fallback_service`] so it only
/// sees requests no real route matched.
pub fn router(web_dir: PathBuf) -> Router {
    let root = match std::fs::canonicalize(&web_dir) {
        Ok(path) => path,
        Err(_) => web_dir,
    };
    let index_html = std::fs::read_to_string(root.join(INDEX_FILE)).ok();
    let csp = content_security_policy(index_html.as_deref());
    Router::new()
        .fallback(handle_request)
        .with_state(Arc::new(WebUi { root, csp }))
}

struct WebUi {
    /// Canonicalised web directory; every served file must resolve inside it.
    root: PathBuf,
    /// `Content-Security-Policy` value for HTML responses, including inline-script hashes.
    csp: String,
}

async fn handle_request(State(ui): State<Arc<WebUi>>, request: Request) -> Response {
    let method = request.method();
    if method != Method::GET && method != Method::HEAD {
        return method_not_allowed();
    }
    let path = request.uri().path();
    if is_reserved_path(path) {
        return not_found();
    }
    serve(ui.as_ref(), path, method == Method::HEAD).await
}

fn is_reserved_path(path: &str) -> bool {
    RESERVED_PREFIXES
        .iter()
        .copied()
        .any(|prefix| path.starts_with(prefix))
}

async fn serve(ui: &WebUi, raw_path: &str, head_only: bool) -> Response {
    let Some(segments) = sanitize_path(raw_path) else {
        return not_found();
    };
    if segments.is_empty() {
        return serve_index(ui, head_only).await;
    }

    let has_extension = has_file_extension(&segments);
    let mut candidate = ui.root.clone();
    for segment in &segments {
        candidate.push(segment);
    }
    if let Some(response) = try_file(ui, &candidate, head_only).await {
        return response;
    }
    // Client-side routes like `/pair`, `/settings/x`, or `/<envId>/<threadId>` fall back to the
    // app shell. A missing *asset* (one with an extension) is a real 404.
    if has_extension {
        not_found()
    } else {
        serve_index(ui, head_only).await
    }
}

async fn serve_index(ui: &WebUi, head_only: bool) -> Response {
    let Some((relative, bytes)) = read_within(ui, &ui.root.join(INDEX_FILE)).await else {
        return not_found();
    };
    build_file_response(ui, &relative, bytes, head_only)
}

async fn try_file(ui: &WebUi, candidate: &Path, head_only: bool) -> Option<Response> {
    let Some((relative, bytes)) = read_within(ui, candidate).await else {
        return None;
    };
    Some(build_file_response(ui, &relative, bytes, head_only))
}

/// Canonicalises `path`, confirms it is a regular file inside the web root (which blocks
/// `..` traversal, absolute paths, and symlink escapes), then reads it whole.
async fn read_within(ui: &WebUi, path: &Path) -> Option<(PathBuf, Vec<u8>)> {
    let Ok(canonical) = tokio::fs::canonicalize(path).await else {
        return None;
    };
    let Ok(relative) = canonical.strip_prefix(&ui.root) else {
        return None;
    };
    let relative = relative.to_path_buf();
    let Ok(metadata) = tokio::fs::metadata(&canonical).await else {
        return None;
    };
    if !metadata.is_file() {
        return None;
    }
    let Ok(bytes) = tokio::fs::read(&canonical).await else {
        return None;
    };
    Some((relative, bytes))
}

fn build_file_response(ui: &WebUi, relative: &Path, bytes: Vec<u8>, head_only: bool) -> Response {
    let mime = mime_for(relative);
    let cache = if relative.starts_with(ASSETS_DIR) {
        IMMUTABLE_CACHE
    } else {
        NO_CACHE
    };
    let is_html = mime.starts_with("text/html");
    let body = if head_only {
        Body::empty()
    } else {
        Body::from(bytes)
    };
    let mut response = Response::new(body);
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    apply_security_headers(headers, is_html.then_some(ui.csp.as_str()));
    response
}

/// Percent-decodes a request path and splits it into safe, normal-only segments.
///
/// Rejects malformed escapes, NUL bytes, backslashes, `..` segments, and anything that is not
/// a plain path component. Returns `None` for traversal attempts so callers answer 404.
fn sanitize_path(raw_path: &str) -> Option<Vec<String>> {
    let Some(decoded) = percent_decode(raw_path) else {
        return None;
    };
    let mut segments = Vec::new();
    for segment in decoded.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".."
            || segment.contains('\0')
            || segment.contains('\\')
            || segment.contains('\r')
            || segment.contains('\n')
        {
            return None;
        }
        let mut components = Path::new(segment).components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(name)), None) => {
                segments.push(name.to_string_lossy().into_owned());
            }
            _ => return None,
        }
    }
    Some(segments)
}

fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes.get(index) {
            Some(b'%') => {
                let high = bytes.get(index + 1).and_then(|byte| hex_value(*byte));
                let low = bytes.get(index + 2).and_then(|byte| hex_value(*byte));
                let (Some(high), Some(low)) = (high, low) else {
                    return None;
                };
                out.push((high << 4) | low);
                index += 3;
            }
            Some(byte) => {
                out.push(*byte);
                index += 1;
            }
            None => break,
        }
    }
    String::from_utf8(out).ok()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn has_file_extension(segments: &[String]) -> bool {
    segments
        .last()
        .is_some_and(|segment| Path::new(segment).extension().is_some())
}

fn mime_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn apply_security_headers(headers: &mut HeaderMap, csp: Option<&str>) {
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    if let Some(csp) = csp
        && let Ok(value) = HeaderValue::from_str(csp)
    {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
}

fn text_response(status: StatusCode, message: &'static str) -> Response {
    let mut response = (status, message).into_response();
    apply_security_headers(response.headers_mut(), None);
    response
}

fn not_found() -> Response {
    text_response(StatusCode::NOT_FOUND, "Not Found")
}

fn method_not_allowed() -> Response {
    let mut response = text_response(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed");
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
    response
}

/// Builds the page CSP. Inline `<script>` blocks are allowed by SHA-256 hash (never
/// `'unsafe-inline'` for scripts); external scripts and bundles need only `'self'`.
fn content_security_policy(index_html: Option<&str>) -> String {
    let hashes = match index_html {
        Some(html) => inline_script_hashes(html),
        None => Vec::new(),
    };
    let script_hashes = if hashes.is_empty() {
        String::new()
    } else {
        format!(" {}", hashes.join(" "))
    };
    // The bundled terminal and avatar runtimes compile WebAssembly in the browser.
    format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'{script_hashes}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob: https: http:; media-src 'self' blob: https: http:; \
         font-src 'self' data:; connect-src 'self' https: wss: http: ws:; \
         worker-src 'self' blob:; manifest-src 'self'; frame-src 'self' https: http:; \
         object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    )
}

fn inline_script_hashes(html: &str) -> Vec<String> {
    let mut hashes = Vec::new();
    let mut remaining = html;
    while let Some((_, after_open)) = remaining.split_once("<script") {
        let Some((attributes, after_tag)) = after_open.split_once('>') else {
            break;
        };
        let Some((body_text, after_body)) = after_tag.split_once("</script") else {
            break;
        };
        if !has_src_attribute(attributes) && !body_text.trim().is_empty() {
            hashes.push(script_hash(body_text));
        }
        remaining = after_body;
    }
    hashes
}

fn has_src_attribute(attributes: &str) -> bool {
    attributes.split_whitespace().any(|attribute| {
        let lower = attribute.to_ascii_lowercase();
        lower == "src" || lower.starts_with("src=")
    })
}

fn script_hash(body_text: &str) -> String {
    let digest = Sha256::digest(body_text.as_bytes());
    let encoded = base64::engine::general_purpose::STANDARD.encode(digest);
    format!("'sha256-{encoded}'")
}

#[cfg(test)]
mod tests {
    use super::{
        content_security_policy, has_file_extension, inline_script_hashes, mime_for,
        percent_decode, sanitize_path,
    };
    use std::path::Path;

    fn segments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn sanitize_path_accepts_plain_and_encoded_segments() {
        assert_eq!(sanitize_path("/"), Some(Vec::<String>::new()));
        assert_eq!(
            sanitize_path("/assets/app.js"),
            Some(segments(&["assets", "app.js"]))
        );
        assert_eq!(
            sanitize_path("/settings/x"),
            Some(segments(&["settings", "x"]))
        );
        assert_eq!(
            sanitize_path("/foo%2Fbar.js"),
            Some(segments(&["foo", "bar.js"]))
        );
        assert_eq!(percent_decode("a%20b").as_deref(), Some("a b"));
    }

    #[test]
    fn sanitize_path_rejects_traversal_and_unsafe_bytes() {
        for bad in [
            "/../Cargo.toml",
            "/%2e%2e/Cargo.toml",
            "/%2E%2E/%2E%2E/etc/passwd",
            "/assets/%2e%2e/Cargo.toml",
            "/foo%00bar",
            "/foo%5cbar",
            "/foo%zz",
            "/%ff",
        ] {
            assert_eq!(sanitize_path(bad), None, "path {bad}");
        }
    }

    #[test]
    fn extension_detection_drives_the_spa_fallback() {
        assert!(has_file_extension(&segments(&["assets", "missing.js"])));
        assert!(has_file_extension(&segments(&["manifest.webmanifest"])));
        assert!(!has_file_extension(&segments(&["pair"])));
        assert!(!has_file_extension(&segments(&["settings", "x"])));
        assert!(!has_file_extension(&segments(&["env_1", "thread_2"])));
        assert!(!has_file_extension(&[]));
    }

    #[test]
    fn mime_table_covers_the_built_bundle() {
        assert_eq!(
            mime_for(Path::new("index.html")),
            "text/html; charset=utf-8"
        );
        assert_eq!(
            mime_for(Path::new("assets/app.js")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            mime_for(Path::new("app.mjs")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(mime_for(Path::new("app.css")), "text/css; charset=utf-8");
        assert_eq!(
            mime_for(Path::new("manifest.webmanifest")),
            "application/manifest+json"
        );
        assert_eq!(mime_for(Path::new("logo.svg")), "image/svg+xml");
        assert_eq!(mime_for(Path::new("font.woff2")), "font/woff2");
        assert_eq!(mime_for(Path::new("module.wasm")), "application/wasm");
        assert_eq!(
            mime_for(Path::new("file.unknown")),
            "application/octet-stream"
        );
    }

    #[test]
    fn csp_uses_hashes_for_inline_scripts_not_unsafe_inline() {
        let html = "<script>console.log(1)</script>";
        let hashes = inline_script_hashes(html);
        assert_eq!(
            hashes,
            vec!["'sha256-CihokcEcBW4atb/CW/XWsvWwbTjqwQlE9nj9ii5ww5M='".to_string()]
        );
        let csp = content_security_policy(Some(html));
        assert!(csp.contains("'sha256-CihokcEcBW4atb/CW/XWsvWwbTjqwQlE9nj9ii5ww5M='"));
        assert!(csp.split(';').any(|directive| {
            let directive = directive.trim();
            directive.starts_with("script-src 'self' 'wasm-unsafe-eval' 'sha256-")
                && !directive.contains("'unsafe-inline'")
                && !directive.contains("'unsafe-eval'")
        }));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("object-src 'none'"));
    }

    #[test]
    fn csp_skips_external_scripts_and_keeps_self_only() {
        let html = "<script src=\"/boot-theme.js\"></script><script type=\"module\" src=\"/assets/app.js\"></script>";
        assert!(inline_script_hashes(html).is_empty());
        let csp = content_security_policy(Some(html));
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval';"));
        assert!(!csp.contains("'sha256-"));
    }
}
