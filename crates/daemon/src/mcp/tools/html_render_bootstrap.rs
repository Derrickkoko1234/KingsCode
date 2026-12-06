//! Adds the client bootstrap to a page `html_render` publishes, as `injectHtmlRenderBootstrap` in
//! `@t3tools/shared/htmlRender` does: the theme variables the page can style with, frame
//! auto-sizing, link and image handling, and shortcut forwarding.
//!
//! `html_render_bootstrap.html` is `htmlRenderBootstrapHead()` from that package; a shared test
//! fails when the two drift (`UPDATE_HTML_RENDER_BOOTSTRAP=1` regenerates the file).

/// The page-independent part of the bootstrap: theme style and bootstrap script.
const BOOTSTRAP_HEAD: &str = include_str!("html_render_bootstrap.html");

/// Elements whose contents are not markup, so a `<head>` inside them is not the page's head.
const RAW_TEXT_ELEMENTS: [&str; 10] = [
    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes", "noscript",
    "template",
];

/// `html` with the bootstrap inserted at the start of its head (adding a head when it has none).
pub(super) fn inject_html_render_bootstrap(html: &str) -> String {
    let scan = blank_non_markup(html);
    let markup = bootstrap_markup(&scan);
    let insert_at = match tag_end(&scan, "head") {
        Some(at) => Some((at, false)),
        None => match tag_end(&scan, "html") {
            Some(at) => Some((at, true)),
            None => doctype_end(&scan).map(|at| (at, true)),
        },
    };
    let (at, wrap) = match insert_at {
        Some(found) => found,
        None => return format!("<!doctype html><head>{markup}</head>{html}"),
    };
    let (Some(before), Some(after)) = (html.get(..at), html.get(at..)) else {
        return format!("<!doctype html><head>{markup}</head>{html}");
    };
    if wrap {
        format!("{before}<head>{markup}</head>{after}")
    } else {
        format!("{before}{markup}{after}")
    }
}

fn bootstrap_markup(scan: &str) -> String {
    let head: String = scan.chars().take(4096).collect();
    let mut markup = String::new();
    if !has_meta_with(&head, |tag| tag.contains("charset")) {
        markup.push_str("<meta charset=\"utf-8\">");
    }
    if !has_meta_with(scan, is_viewport_meta) {
        markup.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">");
    }
    markup.push_str(BOOTSTRAP_HEAD);
    markup
}

/// Whether some `<meta ...>` tag in lowercased `scan` satisfies `test` (given the tag's text).
fn has_meta_with(scan: &str, test: impl Fn(&str) -> bool) -> bool {
    let mut rest = scan;
    while let Some(start) = rest.find("<meta") {
        let Some(after) = rest.get(start + "<meta".len()..) else {
            return false;
        };
        if !after.starts_with(|c: char| c.is_ascii_whitespace()) {
            rest = after;
            continue;
        }
        let end = match after.find('>') {
            Some(end) => end,
            None => after.len(),
        };
        if after.get(..end).is_some_and(&test) {
            return true;
        }
        rest = after;
    }
    false
}

fn is_viewport_meta(tag: &str) -> bool {
    let mut rest = tag;
    while let Some(at) = rest.find("name") {
        let Some(after) = rest.get(at + "name".len()..) else {
            return false;
        };
        let value = after.trim_start();
        if let Some(value) = value.strip_prefix('=') {
            let value = value.trim_start().trim_start_matches(['"', '\'']);
            if value.starts_with("viewport") {
                return true;
            }
        }
        rest = after;
    }
    false
}

/// `html` lowercased (ASCII), with comments and raw-text elements replaced by spaces of the same
/// byte length, so offsets still line up with `html`.
fn blank_non_markup(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut rest = lower.as_str();
    while let Some(open) = rest.find('<') {
        let (Some(text), Some(from_tag)) = (rest.get(..open), rest.get(open..)) else {
            break;
        };
        out.push_str(text);
        let skipped = if from_tag.starts_with("<!--") {
            Some(match from_tag.get(4..).and_then(|body| body.find("-->")) {
                Some(end) => end + 4 + 3,
                None => from_tag.len(),
            })
        } else if starts_tag(from_tag, "plaintext") {
            Some(from_tag.len())
        } else {
            RAW_TEXT_ELEMENTS
                .iter()
                .find(|name| starts_tag(from_tag, name))
                .map(|name| raw_text_element_len(from_tag, name))
        };
        match skipped {
            Some(len) => {
                out.push_str(&" ".repeat(len));
                rest = match from_tag.get(len..) {
                    Some(remaining) => remaining,
                    None => "",
                };
            }
            None => {
                out.push('<');
                rest = match from_tag.get(1..) {
                    Some(remaining) => remaining,
                    None => "",
                };
            }
        }
    }
    out.push_str(rest);
    // A multi-byte character is never ASCII-lowercased, so lengths match; fall back to the
    // lowercased page if they somehow do not.
    if out.len() == lower.len() { out } else { lower }
}

/// Whether `text` starts with the opening tag `<name` (not a longer name such as `<header`).
fn starts_tag(text: &str, name: &str) -> bool {
    let Some(after) = text.strip_prefix('<').and_then(|t| t.strip_prefix(name)) else {
        return false;
    };
    after.is_empty() || after.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
}

/// Byte length of the raw-text element at the start of `text`, through its end tag (or the rest
/// of the page when it is never closed).
fn raw_text_element_len(text: &str, name: &str) -> usize {
    let close = format!("</{name}");
    let mut offset = 1;
    while let Some(found) = text.get(offset..).and_then(|rest| rest.find(&close)) {
        let close_at = offset + found;
        let after_name = close_at + close.len();
        let Some(after) = text.get(after_name..) else {
            break;
        };
        if after.is_empty() || after.starts_with(|c: char| c.is_ascii_whitespace() || c == '>') {
            return match after.find('>') {
                Some(end) => after_name + end + 1,
                None => text.len(),
            };
        }
        offset = after_name;
    }
    text.len()
}

/// Byte offset just past the first `<name ...>` opening tag in `scan`, skipping quoted values.
fn tag_end(scan: &str, name: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(found) = scan.get(offset..).and_then(|rest| rest.find('<')) {
        let start = offset + found;
        let Some(from_tag) = scan.get(start..) else {
            return None;
        };
        if starts_tag(from_tag, name) {
            let mut quote: Option<char> = None;
            for (index, c) in from_tag.char_indices() {
                match quote {
                    Some(open) if c == open => quote = None,
                    Some(_) => {}
                    None if c == '"' || c == '\'' => quote = Some(c),
                    None if c == '<' && index > 0 => break,
                    None if c == '>' => return Some(start + index + 1),
                    None => {}
                }
            }
        }
        offset = start + 1;
    }
    None
}

/// Byte offset just past a leading `<!doctype ...>`.
fn doctype_end(scan: &str) -> Option<usize> {
    let trimmed = scan.trim_start();
    if !trimmed.starts_with("<!doctype") {
        return None;
    }
    let leading = scan.len() - trimmed.len();
    trimmed.find('>').map(|end| leading + end + 1)
}

#[cfg(test)]
mod tests {
    use super::{BOOTSTRAP_HEAD, inject_html_render_bootstrap};

    const METAS: &str = "<meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">";

    #[test]
    fn bootstrap_asset_is_the_theme_style_and_script() {
        assert!(BOOTSTRAP_HEAD.starts_with("<style id=\"t3-theme\">"));
        assert!(BOOTSTRAP_HEAD.ends_with("</script>"));
    }

    #[test]
    fn inserts_at_the_start_of_an_existing_head() {
        let page = "<!DOCTYPE html><html lang=\"en\"><HEAD data-x='a>b'><title>T</title></HEAD><body>x</body></html>";
        assert_eq!(
            inject_html_render_bootstrap(page),
            format!(
                "<!DOCTYPE html><html lang=\"en\"><HEAD data-x='a>b'>{METAS}{BOOTSTRAP_HEAD}<title>T</title></HEAD><body>x</body></html>"
            )
        );
    }

    #[test]
    fn adds_a_head_after_html_or_doctype_or_at_the_start() {
        assert_eq!(
            inject_html_render_bootstrap("<html><body>x</body></html>"),
            format!("<html><head>{METAS}{BOOTSTRAP_HEAD}</head><body>x</body></html>")
        );
        assert_eq!(
            inject_html_render_bootstrap("  <!doctype html><p>x</p>"),
            format!("  <!doctype html><head>{METAS}{BOOTSTRAP_HEAD}</head><p>x</p>")
        );
        assert_eq!(
            inject_html_render_bootstrap("<svg></svg>"),
            format!("<!doctype html><head>{METAS}{BOOTSTRAP_HEAD}</head><svg></svg>")
        );
    }

    #[test]
    fn ignores_heads_inside_comments_scripts_and_header_elements() {
        let page = "<!-- <head> --><script>var s = '<head>';</script><header>h</header><svg/>";
        assert_eq!(
            inject_html_render_bootstrap(page),
            format!("<!doctype html><head>{METAS}{BOOTSTRAP_HEAD}</head>{page}")
        );
    }

    #[test]
    fn keeps_a_page_charset_and_viewport() {
        let page = "<head><meta charset=utf-8><meta name='viewport' content='width=400'></head>";
        assert_eq!(
            inject_html_render_bootstrap(page),
            format!(
                "<head>{BOOTSTRAP_HEAD}<meta charset=utf-8><meta name='viewport' content='width=400'></head>"
            )
        );
    }

    #[test]
    fn handles_multibyte_text() {
        let page = "<p>héllo → wörld</p><head>";
        let injected = inject_html_render_bootstrap(page);
        assert!(injected.starts_with("<p>héllo → wörld</p><head><meta charset"));
    }
}
