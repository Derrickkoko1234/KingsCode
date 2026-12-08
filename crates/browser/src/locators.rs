//! Page-side JavaScript helpers for resolving Playwright-style locators and CSS selectors,
//! checking visibility/actionability, reading visible text, selecting `<select>` options,
//! and probing editable targets for streamed touch viewers.

/// Shared JS snippet defining `resolveTarget(spec)` inside an IIFE.
///
/// Supports:
/// - `role=<role>[name="..."]` or `role=<role>`
/// - `text=<text>` / `text="..."`
/// - `label=<text>`
/// - `placeholder=<text>`
/// - `testid=<id>`
/// - `css=<selector>` or plain CSS selector (searching document and open shadow roots)
pub const LOCATOR_RESOLVER_JS: &str = r#"
function __kcAllElements(root) {
  const out = [];
  const stack = [root];
  while (stack.length > 0 && out.length < 15000) {
    const node = stack.pop();
    if (!node) continue;
    if (node.nodeType === 1) {
      out.push(node);
      if (node.shadowRoot) stack.push(node.shadowRoot);
    }
    const children = node.children || node.childNodes;
    if (children) {
      for (let i = children.length - 1; i >= 0; i--) {
        if (children[i] && children[i].nodeType === 1) stack.push(children[i]);
      }
    }
  }
  return out;
}

function __kcIsVisible(el) {
  if (!el || el.nodeType !== 1) return false;
  const style = window.getComputedStyle(el);
  if (!style || style.visibility === "hidden" || style.display === "none" || style.opacity === "0") {
    return false;
  }
  const rect = el.getBoundingClientRect();
  return rect.width > 0 && rect.height > 0;
}

function __kcNorm(s) {
  return String(s || "").replace(/\s+/g, " ").trim();
}

function __kcImplicitRole(el) {
  const explicit = (el.getAttribute && el.getAttribute("role")) || "";
  if (explicit) return explicit.trim().toLowerCase().split(/\s+/)[0];
  const tag = (el.tagName || "").toLowerCase();
  if (tag === "button" || tag === "summary") return "button";
  if (tag === "a" && el.hasAttribute("href")) return "link";
  if (tag === "textarea") return "textbox";
  if (tag === "select") return el.multiple ? "listbox" : "combobox";
  if (tag === "option") return "option";
  if (tag === "img") return "img";
  if (tag === "nav") return "navigation";
  if (tag === "main") return "main";
  if (tag === "form") return "form";
  if (tag === "dialog") return "dialog";
  if (tag === "table") return "table";
  if (tag === "tr") return "row";
  if (tag === "td" || tag === "th") return "cell";
  if (/^h[1-6]$/.test(tag)) return "heading";
  if (tag === "input") {
    const t = (el.getAttribute("type") || "text").toLowerCase();
    if (t === "button" || t === "submit" || t === "reset") return "button";
    if (t === "checkbox") return "checkbox";
    if (t === "radio") return "radio";
    if (t === "search") return "searchbox";
    if (t === "number") return "spinbutton";
    if (t === "range") return "slider";
    if (t === "hidden") return "none";
    return "textbox";
  }
  return "";
}

function __kcAccessibleName(el) {
  const ariaLabel = el.getAttribute && el.getAttribute("aria-label");
  if (ariaLabel && ariaLabel.trim()) return __kcNorm(ariaLabel);
  const labelledBy = el.getAttribute && el.getAttribute("aria-labelledby");
  if (labelledBy) {
    const parts = labelledBy.split(/\s+/).map((id) => {
      const ref = document.getElementById(id);
      return ref ? __kcNorm(ref.innerText || ref.textContent) : "";
    }).filter(Boolean);
    if (parts.length > 0) return parts.join(" ");
  }
  if (el.labels && el.labels.length > 0) {
    const parts = Array.from(el.labels).map((l) => __kcNorm(l.innerText || l.textContent)).filter(Boolean);
    if (parts.length > 0) return parts.join(" ");
  }
  const tag = (el.tagName || "").toLowerCase();
  if (tag === "input") {
    const t = (el.getAttribute("type") || "text").toLowerCase();
    if ((t === "button" || t === "submit" || t === "reset") && el.value) return __kcNorm(el.value);
    if (el.placeholder) return __kcNorm(el.placeholder);
  }
  if (tag === "textarea" && el.placeholder) return __kcNorm(el.placeholder);
  if (tag === "img" && el.alt) return __kcNorm(el.alt);
  const title = el.getAttribute && el.getAttribute("title");
  const text = __kcNorm(el.innerText || el.textContent);
  return text || __kcNorm(title);
}

function __kcUnquote(raw) {
  const trimmed = raw.trim();
  if ((trimmed.startsWith('"') && trimmed.endsWith('"')) || (trimmed.startsWith("'") && trimmed.endsWith("'"))) {
    return trimmed.slice(1, -1).replace(/\\(["'\\])/g, "$1");
  }
  return trimmed;
}

function __kcQueryCssDeep(selector) {
  try {
    const direct = document.querySelectorAll(selector);
    if (direct.length > 0) return Array.from(direct);
  } catch (e) {
    return [];
  }
  const found = [];
  for (const el of __kcAllElements(document)) {
    if (el.shadowRoot) {
      try {
        for (const match of el.shadowRoot.querySelectorAll(selector)) found.push(match);
      } catch (_) {}
    }
  }
  return found;
}

function __kcResolveTarget(spec) {
  const raw = String(spec || "").trim();
  if (!raw) return null;
  let candidates = [];
  if (raw.startsWith("role=")) {
    const rest = raw.slice(5).trim();
    const m = /^([a-zA-Z0-9_-]+)(?:\[\s*name\s*=\s*(.+)\s*\])?$/.exec(rest);
    if (m) {
      const wantRole = m[1].toLowerCase();
      const wantName = m[2] ? __kcUnquote(m[2]).toLowerCase() : null;
      const all = __kcAllElements(document);
      const exact = [];
      const partial = [];
      for (const el of all) {
        if (__kcImplicitRole(el) !== wantRole) continue;
        if (wantName === null) {
          exact.push(el);
        } else {
          const acc = __kcAccessibleName(el).toLowerCase();
          if (acc === wantName) exact.push(el);
          else if (acc.includes(wantName)) partial.push(el);
        }
      }
      candidates = exact.length > 0 ? exact : partial;
    }
  } else if (raw.startsWith("text=")) {
    const needle = __kcUnquote(raw.slice(5)).toLowerCase();
    const all = __kcAllElements(document);
    const exact = [];
    const partial = [];
    for (const el of all) {
      if (el.tagName === "SCRIPT" || el.tagName === "STYLE") continue;
      const txt = __kcNorm(el.innerText || el.textContent).toLowerCase();
      if (!txt) continue;
      if (txt === needle) exact.push(el);
      else if (txt.includes(needle)) partial.push(el);
    }
    // Prefer deepest matching element so we don't click `<body>`.
    candidates = (exact.length > 0 ? exact : partial).reverse();
  } else if (raw.startsWith("label=")) {
    const needle = __kcUnquote(raw.slice(6)).toLowerCase();
    const isControl = (el) => {
      const tag = (el.tagName || "").toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select") return true;
      if (el.isContentEditable) return true;
      const role = __kcImplicitRole(el);
      return ["textbox", "searchbox", "combobox", "listbox", "checkbox", "radio", "switch", "spinbutton", "slider"].includes(role);
    };
    const exact = [];
    const partial = [];
    for (const el of __kcAllElements(document)) {
      if ((el.tagName || "").toLowerCase() === "label" && el.control) {
        const ltxt = __kcNorm(el.innerText || el.textContent).toLowerCase();
        if (ltxt === needle) exact.push(el.control);
        else if (ltxt.includes(needle)) partial.push(el.control);
        continue;
      }
      if (!isControl(el)) continue;
      const acc = __kcAccessibleName(el).toLowerCase();
      if (acc === needle) exact.push(el);
      else if (acc.includes(needle)) partial.push(el);
    }
    candidates = exact.length > 0 ? exact : partial;
  } else if (raw.startsWith("placeholder=")) {
    const needle = __kcUnquote(raw.slice(12)).toLowerCase();
    for (const el of __kcAllElements(document)) {
      const ph = __kcNorm(el.getAttribute && el.getAttribute("placeholder")).toLowerCase();
      if (ph && (ph === needle || ph.includes(needle))) candidates.push(el);
    }
  } else if (raw.startsWith("testid=")) {
    const id = __kcUnquote(raw.slice(7));
    candidates = __kcQueryCssDeep(`[data-testid="${CSS.escape(id)}"]`);
  } else if (raw.startsWith("css=")) {
    candidates = __kcQueryCssDeep(raw.slice(4).trim());
  } else {
    candidates = __kcQueryCssDeep(raw);
  }

  for (const el of candidates) {
    if (__kcIsVisible(el)) return el;
  }
  return candidates[0] || null;
}
"#;

/// Builds a JS expression that resolves a target, scrolls it into view, and returns its center
/// coordinates and basic metadata as JSON.
pub fn resolve_point_script(target_json: &str) -> String {
    format!(
        r#"(() => {{
{LOCATOR_RESOLVER_JS}
const el = __kcResolveTarget({target_json});
if (!el) return {{ found: false }};
try {{ el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }}); }} catch (_) {{}}
const rect = el.getBoundingClientRect();
const visible = __kcIsVisible(el);
const disabled = Boolean(el.disabled || el.getAttribute("aria-disabled") === "true");
return {{
  found: true,
  visible,
  disabled,
  tagName: (el.tagName || "").toLowerCase(),
  x: rect.left + rect.width / 2,
  y: rect.top + rect.height / 2,
  width: rect.width,
  height: rect.height
}};
}})()"#
    )
}

/// Builds a JS expression that focuses an element and optionally clears its current value.
pub fn focus_and_maybe_clear_script(target_json: &str, clear: bool) -> String {
    let clear_flag = if clear { "true" } else { "false" };
    format!(
        r#"(() => {{
{LOCATOR_RESOLVER_JS}
const el = __kcResolveTarget({target_json});
if (!el) return {{ found: false }};
try {{ el.scrollIntoView({{ block: "center", inline: "center", behavior: "instant" }}); }} catch (_) {{}}
el.focus();
if ({clear_flag}) {{
  if (el.isContentEditable) {{
    el.textContent = "";
    el.dispatchEvent(new Event("input", {{ bubbles: true }}));
  }} else if ("value" in el) {{
    const proto = Object.getPrototypeOf(el);
    const desc = Object.getOwnPropertyDescriptor(proto, "value");
    if (desc && desc.set) desc.set.call(el, "");
    else el.value = "";
    el.dispatchEvent(new Event("input", {{ bubbles: true }}));
    el.dispatchEvent(new Event("change", {{ bubbles: true }}));
  }}
}}
const rect = el.getBoundingClientRect();
return {{
  found: true,
  x: rect.left + rect.width / 2,
  y: rect.top + rect.height / 2
}};
}})()"#
    )
}

/// Builds a JS expression that selects option(s) on a `<select>` element by value or label.
pub fn select_option_script(target_json: &str, values_json: &str) -> String {
    format!(
        r#"(() => {{
{LOCATOR_RESOLVER_JS}
const el = __kcResolveTarget({target_json});
if (!el) return {{ ok: false, error: "Element not found." }};
if ((el.tagName || "").toLowerCase() !== "select") {{
  return {{ ok: false, error: "Target element is not a <select>." }};
}}
const wanted = {values_json};
const selected = [];
const options = Array.from(el.options || []);
for (const opt of options) opt.selected = false;
for (const want of wanted) {{
  const match = options.find((opt) => opt.value === want || __kcNorm(opt.label || opt.textContent) === want);
  if (match) {{
    match.selected = true;
    selected.push(match.value);
    if (!el.multiple) break;
  }}
}}
el.dispatchEvent(new Event("input", {{ bubbles: true }}));
el.dispatchEvent(new Event("change", {{ bubbles: true }}));
return {{ ok: true, selected }};
}})()"#
    )
}

/// Builds a JS expression that returns `{ url, title, visibleText, width, height }` for snapshots.
pub const PAGE_METADATA_SCRIPT: &str = r#"(() => {
const text = document.body ? String(document.body.innerText || "").trim() : "";
return {
  url: String(location.href || ""),
  title: String(document.title || ""),
  visibleText: text.slice(0, 32000),
  width: Math.max(1, Math.round(window.innerWidth || 0)),
  height: Math.max(1, Math.round(window.innerHeight || 0))
};
})()"#;

/// Builds a JS expression that checks whether an element/text/url wait condition is satisfied.
pub fn wait_condition_script(
    target_json: Option<&str>,
    text_json: Option<&str>,
    url_includes_json: Option<&str>,
) -> String {
    let target_expr = match target_json {
        Some(t) => t,
        None => "null",
    };
    let text_expr = match text_json {
        Some(t) => t,
        None => "null",
    };
    let url_expr = match url_includes_json {
        Some(u) => u,
        None => "null",
    };
    format!(
        r#"(() => {{
{LOCATOR_RESOLVER_JS}
const target = {target_expr};
const wantText = {text_expr};
const wantUrl = {url_expr};
if (wantUrl !== null && !String(location.href || "").includes(wantUrl)) return false;
if (wantText !== null) {{
  const bodyText = document.body ? String(document.body.innerText || "") : "";
  if (!bodyText.includes(wantText)) return false;
}}
if (target !== null) {{
  const el = __kcResolveTarget(target);
  if (!el || !__kcIsVisible(el)) return false;
}}
return true;
}})()"#
    )
}

/// Builds a JS expression that probes whether the element at `(x, y)` is editable (for touch viewers).
pub fn probe_editable_script(x: f64, y: f64) -> String {
    format!(
        r#"(() => {{
const el = document.elementFromPoint({x}, {y});
if (!el) return false;
if (el.isContentEditable) return true;
const tag = (el.tagName || "").toLowerCase();
if (tag === "textarea") return !el.disabled && !el.readOnly;
if (tag === "input") {{
  const t = (el.getAttribute("type") || "text").toLowerCase();
  return !el.disabled && !el.readOnly && !["button","submit","reset","checkbox","radio","file","image","range","color"].includes(t);
}}
return false;
}})()"#
    )
}
