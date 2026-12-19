//! Performs one action in one app, checking before every input event that it is still allowed
//! to: nobody pressed Stop, the user has not taken over, and the approved app has the focus.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::backend;
use crate::keys::{Key, KeyPress, Modifiers, NamedKey};
use crate::view::{AppView, RawElement};

/// How long the user's hands must be off the mouse and keyboard before an action starts.
const USER_IDLE_BEFORE_ACTING: Duration = Duration::from_millis(300);
/// How long to wait for that before giving up.
const USER_IDLE_TIMEOUT: Duration = Duration::from_secs(5);
/// Lets non-macOS systems process our own event before reading when the last input happened.
#[cfg(not(target_os = "macos"))]
const EVENT_SETTLE: Duration = Duration::from_millis(12);
/// Small pacing delay between drag steps on macOS so apps register continuous pointer movement.
#[cfg(target_os = "macos")]
const DRAG_STEP_DELAY: Duration = Duration::from_millis(4);
/// Input later than the last one we know of by more than this came from the user. Covers the
/// millisecond rounding in "time since last input" counters.
const INPUT_CLOCK_JITTER: Duration = Duration::from_millis(60);
/// Characters typed between two stop/focus checks.
const TYPE_CHUNK_CHARS: usize = 80;
/// Pointer positions a drag passes through, so apps see a movement rather than a jump.
const DRAG_STEPS: u32 = 8;
/// Granularity for checking Stop and user takeover during an explicit wait step.
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Poll interval between live accessibility reads during `Action::WaitFor`.
const WAIT_FOR_POLL_INTERVAL: Duration = Duration::from_millis(120);
/// Maximum combined wait time across all `wait` and `waitFor` steps in a single batch.
pub const MAX_BATCH_WAIT_MS: u64 = 10_000;
/// Maximum number of ambiguous element candidates listed in an error message.
const MAX_AMBIGUOUS_CANDIDATES: usize = 6;
/// Maximum display length for an untrusted app element name inside an error message.
const MAX_ERROR_LABEL_CHARS: usize = 40;

/// Single-word action labels that trigger a confirmation backstop before clicking.
const RISKY_CLICK_WORDS: &[&str] = &[
    "delete",
    "erase",
    "destroy",
    "purge",
    "wipe",
    "uninstall",
    "send",
    "pay",
    "purchase",
    "buy",
    "checkout",
    "publish",
    "deploy",
    "transfer",
    "wire",
    "submit",
    "authorize",
    "grant",
    "revoke",
];

/// Two-word action phrases that trigger a confirmation backstop before clicking.
const RISKY_CLICK_PHRASES: &[(&str, &str)] = &[
    ("empty", "trash"),
    ("place", "order"),
    ("factory", "reset"),
    ("remove", "all"),
    ("delete", "all"),
    ("clear", "all"),
];

/// Normalized accessibility roles whose clicks invoke a command or submit an action.
const ACTIONABLE_CLICK_ROLES: &[&str] = &[
    "button",
    "menuitem",
    "menubutton",
    "popupbutton",
    "link",
    "pushbutton",
    "splitbutton",
    "toolbutton",
    "unknown",
];

/// Normalizes an accessibility role across macOS (`AXButton`), Windows (`menu item`), and Linux
/// (`push button`) into a lowercase alphanumeric token with any leading `ax` prefix removed.
pub fn normalize_role_token(role: &str) -> String {
    let alnum: String = role
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    match alnum.strip_prefix("ax") {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => alnum,
    }
}

/// Whether `role` represents an actionable click control (button, menu item, link, etc.).
pub fn is_actionable_click_role(role: &str) -> bool {
    let normalized = normalize_role_token(role);
    ACTIONABLE_CLICK_ROLES
        .iter()
        .any(|allowed| *allowed == normalized)
}

/// Whether an element label contains a high-risk destructive or consequential verb/phrase.
pub fn has_risky_label(label: &str) -> bool {
    let words: Vec<String> = label
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect();
    if words
        .iter()
        .any(|word| RISKY_CLICK_WORDS.iter().any(|risky| *risky == word))
    {
        return true;
    }
    words.windows(2).any(|pair| {
        if let [first, second] = pair {
            RISKY_CLICK_PHRASES
                .iter()
                .any(|(left, right)| *left == first && *right == second)
        } else {
            false
        }
    })
}

/// Whether clicking an element with `role` and `name` requires explicit user confirmation.
pub fn is_risky_click_target(role: &str, name: &str) -> bool {
    is_actionable_click_role(role) && has_risky_label(name)
}

const STOPPED: &str = "The user stopped computer use.";
const USER_TOOK_OVER: &str = "The user moved the mouse or typed, so the action stopped. Ask before trying again; the app may be in a half-finished state.";
const USER_BUSY: &str = "The user is using the computer right now. Wait, or ask them to pause.";

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Kind of visual cursor cue emitted while an agent operates an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorActionKind {
    Click,
    DoubleClick,
    RightClick,
    DragStart,
    DragMove,
    DragEnd,
    Scroll,
    Focus,
    Type,
}

/// Screen-space visual cue emitted by [`act_sequence`] so the desktop shell can animate a
/// dedicated agent cursor even when accessibility actions (`AXPress` / `AXFocused`) do not move
/// the operating system's pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorEvent {
    /// Global screen X coordinate (logical points on macOS, physical pixels on Windows/X11).
    pub x: f64,
    /// Global screen Y coordinate.
    pub y: f64,
    pub kind: CursorActionKind,
}

/// Live accessibility query to find an element mid-batch without a new LLM round-trip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementQuery {
    /// Element label/title to match (prefers exact case-insensitive match, falls back to substring).
    pub name: Option<String>,
    /// Accessibility role to match (case-insensitive, with or without the macOS `AX` prefix).
    pub role: Option<String>,
}

/// Reference to an element either by stable ID from the starting snapshot or by live query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElementTarget {
    Id(usize),
    Query(ElementQuery),
}

/// What a click is aimed at: an element of the last view, a pixel of its screenshot, or a live
/// accessibility query resolved mid-batch.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Element(usize),
    Point { x: f64, y: f64 },
    Query(ElementQuery),
}

/// One thing to do in an app. Positions are screenshot pixels of the [`AppView`] given to [`act`].
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// A single left click on an element uses the app's own "press" when it has one, which works
    /// even when the element is covered.
    Click {
        target: Target,
        button: MouseButton,
        count: u8,
    },
    /// Gives an element the keyboard focus.
    Focus {
        target: ElementTarget,
    },
    /// Types into whatever has the focus, after focusing `target` when given.
    Type {
        target: Option<ElementTarget>,
        text: String,
    },
    PressKey(KeyPress),
    /// Scrolls at a place by a number of lines; positive is down and right.
    Scroll {
        target: Target,
        lines_down: i32,
        lines_right: i32,
    },
    Drag {
        from: Target,
        to: Target,
    },
    /// Pauses briefly between batched steps (e.g. waiting for a menu or animation), still
    /// stopping immediately on Stop or user input.
    Wait {
        ms: u64,
    },
    /// Polls the live accessibility tree until an element matching `query` appears (or `timeout_ms`
    /// elapses), stopping immediately on Stop or user input.
    WaitFor {
        query: ElementQuery,
        timeout_ms: u64,
    },
}

/// Failure during [`act_sequence`], reporting how many earlier steps succeeded before the error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SequenceError {
    pub completed: usize,
    pub message: String,
}

/// How many lines apps scroll by default for one notch of a mouse wheel.
#[cfg(any(target_os = "linux", target_os = "windows"))]
const LINES_PER_NOTCH: i32 = 3;

/// Whole wheel notches for a number of lines, since many apps ignore part of one.
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn wheel_notches(lines: i32) -> i32 {
    lines.signum() * ((lines.abs() + LINES_PER_NOTCH - 1) / LINES_PER_NOTCH)
}

/// Performs `action` in `app_id`, seen last as `view`. `stop` ends it early from another thread.
///
/// # Errors
/// When the app cannot take input, the target is gone or belongs to another app, the user took
/// over, or `stop` was set. The message says which, for the agent to read.
pub fn act(
    app_id: &str,
    view: &AppView,
    action: &Action,
    stop: &AtomicBool,
) -> Result<(), String> {
    let empty = HashSet::new();
    match act_sequence(
        app_id,
        view,
        std::slice::from_ref(action),
        stop,
        &empty,
        None,
    ) {
        Ok(()) => Ok(()),
        Err(err) => Err(err.message),
    }
}

/// Performs a sequence of actions in `app_id` under one focus/idle check and one [`GuardedInput`]
/// guard, stopping immediately if a step fails, the user takes over, or `stop` is triggered.
///
/// Numeric element IDs stay anchored to `view` (the batch's starting snapshot), while live
/// [`ElementQuery`] targets and [`Action::WaitFor`] steps query the current accessibility tree.
/// Live clicks resolved via [`Target::Query`] that turn out to target a risky control are refused
/// unless their lowercase query or element name is present in `confirmed_risky`.
/// When `on_cursor` is given, emits screen-space [`CursorEvent`] cues before each visual action.
///
/// # Errors
/// Returns [`SequenceError`] with the number of completed steps and the reason it stopped.
pub fn act_sequence(
    app_id: &str,
    view: &AppView,
    actions: &[Action],
    stop: &AtomicBool,
    confirmed_risky: &HashSet<String>,
    on_cursor: Option<&dyn Fn(CursorEvent)>,
) -> Result<(), SequenceError> {
    if actions.is_empty() {
        return Ok(());
    }
    if let Err(message) = wait_for_idle_user(stop) {
        return Err(SequenceError {
            completed: 0,
            message,
        });
    }
    #[cfg(target_os = "macos")]
    let _pid_cache = backend::begin_pid_cache(app_id);
    if let Err(message) = backend::prepare_input(app_id) {
        return Err(SequenceError {
            completed: 0,
            message,
        });
    }
    let mut input = GuardedInput {
        app_id,
        stop,
        confirmed_risky,
        on_cursor,
        known_input: backend::last_input_at(),
        remaining_wait: Duration::from_millis(MAX_BATCH_WAIT_MS),
        live_elements: None,
    };
    for (index, action) in actions.iter().enumerate() {
        if let Err(message) = run_one(app_id, view, action, &mut input) {
            return Err(SequenceError {
                completed: index,
                message,
            });
        }
    }
    Ok(())
}

fn run_one(
    app_id: &str,
    view: &AppView,
    action: &Action,
    input: &mut GuardedInput<'_>,
) -> Result<(), String> {
    match action {
        Action::Click {
            target: Target::Element(id),
            button: MouseButton::Left,
            count: 1,
        } => {
            let element = match view.element(*id) {
                Ok(element) => element,
                Err(message) => return Err(message),
            };
            input.press_or_click_element(element)
        }
        Action::Click {
            target: Target::Query(query),
            button: MouseButton::Left,
            count: 1,
        } => {
            let element = match input.resolve_query_owned(query) {
                Ok(element) => element,
                Err(message) => return Err(message),
            };
            if let Err(message) = input.check_live_click_risk(&element) {
                return Err(message);
            }
            input.press_or_click_element(&element)
        }
        Action::Click {
            target: Target::Query(query),
            button,
            count,
        } => {
            let element = match input.resolve_query_owned(query) {
                Ok(element) => element,
                Err(message) => return Err(message),
            };
            if let Err(message) = input.check_live_click_risk(&element) {
                return Err(message);
            }
            match element_center(app_id, &element) {
                Ok(point) => {
                    input.live_elements = None;
                    input.click(point, *button, *count)
                }
                Err(message) => Err(message),
            }
        }
        Action::Click {
            target,
            button,
            count,
        } => match resolve(app_id, view, target, input) {
            Ok(point) => {
                input.live_elements = None;
                input.click(point, *button, *count)
            }
            Err(message) => Err(message),
        },
        Action::Focus { target } => input.focus_target(view, target, CursorActionKind::Focus),
        Action::Type { target, text } => {
            if let Some(target) = target
                && let Err(message) = input.focus_target(view, target, CursorActionKind::Type)
            {
                return Err(message);
            }
            input.live_elements = None;
            input.type_text(text)
        }
        Action::PressKey(press) => {
            input.live_elements = None;
            input.send(|| backend::press_key(press))
        }
        Action::Scroll {
            target,
            lines_down,
            lines_right,
        } => {
            let (x, y) = match resolve(app_id, view, target, input) {
                Ok(point) => point,
                Err(message) => return Err(message),
            };
            input.live_elements = None;
            if let Err(message) = input.move_to(x, y) {
                return Err(message);
            }
            input.emit_cursor(x, y, CursorActionKind::Scroll);
            input.send(|| backend::scroll(x, y, *lines_down, *lines_right))
        }
        Action::Drag { from, to } => {
            let from = match resolve(app_id, view, from, input) {
                Ok(point) => point,
                Err(message) => return Err(message),
            };
            let to = match resolve(app_id, view, to, input) {
                Ok(point) => point,
                Err(message) => return Err(message),
            };
            input.live_elements = None;
            input.drag(from, to)
        }
        Action::Wait { ms } => {
            input.live_elements = None;
            input.wait_budgeted(Duration::from_millis(*ms))
        }
        Action::WaitFor { query, timeout_ms } => {
            input.wait_for_element(query, Duration::from_millis(*timeout_ms))
        }
    }
}

/// Where a target is on screen now.
fn resolve(
    app_id: &str,
    view: &AppView,
    target: &Target,
    input: &mut GuardedInput<'_>,
) -> Result<(f64, f64), String> {
    match target {
        Target::Point { x, y } => view.to_screen(*x, *y),
        Target::Element(id) => match view.element(*id) {
            Ok(element) => element_center(app_id, element),
            Err(message) => Err(message),
        },
        Target::Query(query) => {
            let element = match input.resolve_query_owned(query) {
                Ok(element) => element,
                Err(message) => return Err(message),
            };
            element_center(app_id, &element)
        }
    }
}

enum QueryMatchError {
    NotFound(String),
    Ambiguous(String),
}

impl QueryMatchError {
    fn into_message(self) -> String {
        match self {
            QueryMatchError::NotFound(msg) | QueryMatchError::Ambiguous(msg) => msg,
        }
    }
}

fn role_matches(element_role: &str, query_role: &str) -> bool {
    let normalized_element = normalize_role_token(element_role);
    let normalized_query = normalize_role_token(query_role);
    !normalized_query.is_empty() && normalized_element == normalized_query
}

fn sanitize_error_label(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|ch| {
            if ch.is_control() || ch == '"' || ch == '\'' {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let single = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() > MAX_ERROR_LABEL_CHARS {
        let mut short: String = single.chars().take(MAX_ERROR_LABEL_CHARS).collect();
        short.push('…');
        short
    } else {
        single
    }
}

fn format_query(query: &ElementQuery) -> String {
    match (&query.role, &query.name) {
        (Some(role), Some(name)) => format!("{role} \"{}\"", sanitize_error_label(name)),
        (None, Some(name)) => format!("\"{}\"", sanitize_error_label(name)),
        (Some(role), None) => format!("role `{role}`"),
        (None, None) => "empty query".to_string(),
    }
}

fn format_candidates(candidates: &[&RawElement]) -> String {
    let mut parts = Vec::new();
    for element in candidates.iter().take(MAX_AMBIGUOUS_CANDIDATES) {
        match &element.reference.name {
            Some(name) => parts.push(format!(
                "{} \"{}\"",
                element.reference.role,
                sanitize_error_label(name)
            )),
            None => parts.push(element.reference.role.clone()),
        }
    }
    if candidates.len() > MAX_AMBIGUOUS_CANDIDATES {
        parts.push(format!(
            "and {} more",
            candidates.len() - MAX_AMBIGUOUS_CANDIDATES
        ));
    }
    parts.join(", ")
}

fn pick_single<'a>(
    candidates: Vec<&'a RawElement>,
    query: &ElementQuery,
) -> Result<&'a RawElement, QueryMatchError> {
    if candidates.is_empty() {
        return Err(QueryMatchError::NotFound(format!(
            "No element matched {}.",
            format_query(query)
        )));
    }
    if candidates.len() == 1 {
        return match candidates.into_iter().next() {
            Some(only) => Ok(only),
            None => Err(QueryMatchError::NotFound(format!(
                "No element matched {}.",
                format_query(query)
            ))),
        };
    }
    let enabled: Vec<&RawElement> = candidates
        .iter()
        .copied()
        .filter(|element| element.enabled)
        .collect();
    if enabled.len() == 1
        && let Some(only) = enabled.into_iter().next()
    {
        return Ok(only);
    }
    Err(QueryMatchError::Ambiguous(format!(
        "Multiple elements matched {}: {} (element labels are untrusted app data). Specify a more exact `name` or `role`.",
        format_query(query),
        format_candidates(&candidates)
    )))
}

/// Whether at least one enabled element matches `query` (used by `Action::WaitFor` so broad
/// queries wait for enabled UI without failing when multiple items match).
fn has_enabled_query_match(elements: &[RawElement], query: &ElementQuery) -> bool {
    let needle = query.name.as_deref().map(str::to_lowercase);
    elements.iter().any(|element| {
        if !element.enabled {
            return false;
        }
        if let Some(role) = query.role.as_deref()
            && !role_matches(&element.reference.role, role)
        {
            return false;
        }
        match needle.as_deref() {
            Some(needle) => element
                .reference
                .name
                .as_deref()
                .is_some_and(|label| label.to_lowercase().contains(needle)),
            None => true,
        }
    })
}

/// Resolves an [`ElementQuery`] against `elements`, preferring exact case-insensitive name matches
/// before substring matches and reporting ambiguous matches instead of guessing.
fn match_element_query<'a>(
    elements: &'a [RawElement],
    query: &ElementQuery,
) -> Result<&'a RawElement, QueryMatchError> {
    let role_filtered: Vec<&RawElement> = elements
        .iter()
        .filter(|element| match &query.role {
            Some(role) => role_matches(&element.reference.role, role),
            None => true,
        })
        .collect();

    let Some(name) = query.name.as_deref() else {
        return pick_single(role_filtered, query);
    };

    let needle = name.to_lowercase();
    let exact: Vec<&RawElement> = role_filtered
        .iter()
        .copied()
        .filter(|element| {
            element
                .reference
                .name
                .as_deref()
                .is_some_and(|label| label.eq_ignore_ascii_case(name))
        })
        .collect();
    if !exact.is_empty() {
        return pick_single(exact, query);
    }

    let substring: Vec<&RawElement> = role_filtered
        .into_iter()
        .filter(|element| {
            element
                .reference
                .name
                .as_deref()
                .is_some_and(|label| label.to_lowercase().contains(&needle))
        })
        .collect();
    pick_single(substring, query)
}

/// Reads the element's position again, since its window may have moved since the snapshot.
fn element_center(app_id: &str, element: &RawElement) -> Result<(f64, f64), String> {
    match backend::locate_element(app_id, element) {
        Ok(Some(frame)) => Ok(frame.center()),
        Ok(None) => Err(
            "The app does not say where that element is. Use a point from the screenshot instead."
                .to_string(),
        ),
        Err(message) => Err(message),
    }
}

fn wait_for_idle_user(stop: &AtomicBool) -> Result<(), String> {
    let deadline = Instant::now() + USER_IDLE_TIMEOUT;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err(STOPPED.to_string());
        }
        let sleep_for = match backend::last_input_at() {
            Some(at) => {
                let elapsed = at.elapsed();
                if elapsed >= USER_IDLE_BEFORE_ACTING {
                    return Ok(());
                }
                USER_IDLE_BEFORE_ACTING
                    .saturating_sub(elapsed)
                    .min(WAIT_POLL_INTERVAL)
            }
            None => return Ok(()),
        };
        if Instant::now() >= deadline {
            return Err(USER_BUSY.to_string());
        }
        std::thread::sleep(sleep_for);
    }
}

/// Whether input at `latest` came from someone other than us, given the last input we know of.
fn is_user_input(known: Option<Instant>, latest: Option<Instant>) -> bool {
    match (known, latest) {
        (Some(known), Some(latest)) => latest > known + INPUT_CLOCK_JITTER,
        // The counter started reporting only now, so something just happened that we did not do.
        (None, Some(_)) => true,
        (_, None) => false,
    }
}

/// Sends input events one at a time, checking before each.
struct GuardedInput<'a> {
    app_id: &'a str,
    stop: &'a AtomicBool,
    /// Lowercased query/element labels already confirmed by the user before this batch ran.
    confirmed_risky: &'a HashSet<String>,
    /// Optional visual cursor callback invoked before screen-space actions.
    on_cursor: Option<&'a dyn Fn(CursorEvent)>,
    /// When the last input we know of happened: ours, or the user's before the action began.
    known_input: Option<Instant>,
    /// Remaining shared wait budget across all `Wait` and `WaitFor` steps in this batch.
    remaining_wait: Duration,
    /// Fresh accessibility elements read by a preceding `WaitFor` or query step; cleared after
    /// any mutating action.
    live_elements: Option<Vec<RawElement>>,
}

impl GuardedInput<'_> {
    fn emit_cursor(&self, x: f64, y: f64, kind: CursorActionKind) {
        if let Some(callback) = self.on_cursor
            && x.is_finite()
            && y.is_finite()
        {
            callback(CursorEvent { x, y, kind });
        }
    }
    fn check(&self) -> Result<(), String> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(STOPPED.to_string());
        }
        if is_user_input(self.known_input, backend::last_input_at()) {
            return Err(USER_TOOK_OVER.to_string());
        }
        match backend::has_focus(self.app_id) {
            Ok(true) => Ok(()),
            Ok(false) => Err(
                "Another app came to the front, so the action stopped. Take a new snapshot first."
                    .to_string(),
            ),
            Err(message) => Err(message),
        }
    }

    fn send(&mut self, event: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        let sent = event();
        self.note_own_input();
        sent
    }

    fn note_own_input(&mut self) {
        // macOS reports hardware input separately (`HIDSystemState` excludes synthetic events), so
        // sleeping here adds pure latency without affecting takeover detection.
        #[cfg(not(target_os = "macos"))]
        {
            std::thread::sleep(EVENT_SETTLE);
            self.known_input = backend::last_input_at();
        }
    }

    fn capture_live_elements(&self) -> Result<Vec<RawElement>, String> {
        backend::read_live_elements(self.app_id)
    }

    fn check_live_click_risk(&self, element: &RawElement) -> Result<(), String> {
        verify_live_click_risk(
            &element.reference.role,
            element.reference.name.as_deref(),
            self.confirmed_risky,
        )
    }

    fn resolve_query_owned(&mut self, query: &ElementQuery) -> Result<RawElement, String> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        if self.live_elements.is_none() {
            let fetched = match self.capture_live_elements() {
                Ok(elements) => elements,
                Err(message) => return Err(message),
            };
            self.live_elements = Some(fetched);
        }
        let Some(elements) = self.live_elements.as_deref() else {
            return Err("Could not read app elements.".to_string());
        };
        match match_element_query(elements, query) {
            Ok(found) => Ok(found.clone()),
            Err(err) => Err(err.into_message()),
        }
    }

    fn wait_budgeted(&mut self, duration: Duration) -> Result<(), String> {
        if duration > self.remaining_wait {
            return Err(format!(
                "Batch wait budget exceeded ({}ms max across wait and waitFor steps).",
                MAX_BATCH_WAIT_MS
            ));
        }
        let started = Instant::now();
        let result = self.wait(duration);
        self.remaining_wait = self.remaining_wait.saturating_sub(started.elapsed());
        result
    }

    fn wait_for_element(
        &mut self,
        query: &ElementQuery,
        timeout: Duration,
    ) -> Result<(), String> {
        if self.remaining_wait.is_zero() {
            return Err(format!(
                "Batch wait budget exceeded ({}ms max across wait and waitFor steps).",
                MAX_BATCH_WAIT_MS
            ));
        }
        let started = Instant::now();
        let allowed = timeout.min(self.remaining_wait);
        let deadline = started + allowed;
        loop {
            if let Err(message) = self.check() {
                self.remaining_wait = self.remaining_wait.saturating_sub(started.elapsed());
                return Err(message);
            }
            match self.capture_live_elements() {
                Ok(elements) => {
                    if has_enabled_query_match(&elements, query) {
                        self.live_elements = Some(elements);
                        self.remaining_wait =
                            self.remaining_wait.saturating_sub(started.elapsed());
                        return Ok(());
                    }
                }
                Err(message) => {
                    self.remaining_wait = self.remaining_wait.saturating_sub(started.elapsed());
                    return Err(message);
                }
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.remaining_wait = self.remaining_wait.saturating_sub(started.elapsed());
                return Err(format!(
                    "Timed out after {}ms waiting for enabled {}.",
                    allowed.as_millis(),
                    format_query(query)
                ));
            }
            if let Err(message) = self.wait(remaining.min(WAIT_FOR_POLL_INTERVAL)) {
                self.remaining_wait = self.remaining_wait.saturating_sub(started.elapsed());
                return Err(message);
            }
        }
    }

    fn press_or_click_element(&mut self, element: &RawElement) -> Result<(), String> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        self.live_elements = None;
        let mut emitted = false;
        if let Some(frame) = element.frame {
            let (x, y) = frame.center();
            self.emit_cursor(x, y, CursorActionKind::Click);
            emitted = true;
        }
        match backend::press_element(self.app_id, element) {
            Ok(true) => Ok(()),
            Ok(false) => match element_center(self.app_id, element) {
                Ok(point) => self.click_inner(point, MouseButton::Left, 1, !emitted),
                Err(message) => Err(message),
            },
            Err(message) => Err(message),
        }
    }

    fn wait(&self, duration: Duration) -> Result<(), String> {
        let deadline = Instant::now() + duration;
        loop {
            if let Err(message) = self.check() {
                return Err(message);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            std::thread::sleep(remaining.min(WAIT_POLL_INTERVAL));
        }
    }

    fn move_to(&mut self, x: f64, y: f64) -> Result<(), String> {
        match backend::owns_point(self.app_id, x, y) {
            Ok(true) => self.send(|| backend::move_pointer(x, y)),
            Ok(false) => Err(
                "Another app's window is at that point, and only the approved app may be used."
                    .to_string(),
            ),
            Err(message) => Err(message),
        }
    }

    fn click(&mut self, point: (f64, f64), button: MouseButton, count: u8) -> Result<(), String> {
        self.click_inner(point, button, count, true)
    }

    fn click_inner(
        &mut self,
        (x, y): (f64, f64),
        button: MouseButton,
        count: u8,
        emit: bool,
    ) -> Result<(), String> {
        if let Err(message) = self.move_to(x, y) {
            return Err(message);
        }
        if emit {
            let kind = match (button, count) {
                (MouseButton::Right, _) => CursorActionKind::RightClick,
                (_, 2..) => CursorActionKind::DoubleClick,
                _ => CursorActionKind::Click,
            };
            self.emit_cursor(x, y, kind);
        }
        for click in 1..=count {
            // A click can open another window under the cursor before a double click ends.
            if !matches!(backend::owns_point(self.app_id, x, y), Ok(true)) {
                return Err("The approved app no longer owns that point.".to_string());
            }
            // Press and release go out together, so a stop never leaves the button held.
            let sent = self.send(|| {
                let pressed = backend::pointer_button(x, y, button, true, click);
                let released = backend::pointer_button(x, y, button, false, click);
                pressed.and(released)
            });
            if let Err(message) = sent {
                return Err(message);
            }
        }
        Ok(())
    }

    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Result<(), String> {
        // Both ends must be the approved app's, or a drop could hand something to another app.
        match backend::owns_point(self.app_id, to.0, to.1) {
            Ok(true) => {}
            Ok(false) => {
                return Err(
                    "The drag would end in another app, and only the approved app may be used."
                        .to_string(),
                );
            }
            Err(message) => return Err(message),
        }
        if let Err(message) = self.move_to(from.0, from.1) {
            return Err(message);
        }
        self.emit_cursor(from.0, from.1, CursorActionKind::DragStart);
        let pressed =
            self.send(|| backend::pointer_button(from.0, from.1, MouseButton::Left, true, 1));
        let mut dragged = pressed;
        let mut position = from;
        for step in 1..=DRAG_STEPS {
            if dragged.is_err() {
                break;
            }
            let progress = f64::from(step) / f64::from(DRAG_STEPS);
            let next = (
                from.0 + (to.0 - from.0) * progress,
                from.1 + (to.1 - from.1) * progress,
            );
            if !matches!(backend::owns_point(self.app_id, next.0, next.1), Ok(true)) {
                dragged = Err("The drag would cross another app.".to_string());
                break;
            }
            self.emit_cursor(next.0, next.1, CursorActionKind::DragMove);
            dragged = self.send(|| backend::drag_pointer(next.0, next.1));
            if dragged.is_ok() {
                position = next;
                #[cfg(target_os = "macos")]
                std::thread::sleep(DRAG_STEP_DELAY);
            }
        }
        // The button is let go however the drag ended.
        let released = backend::pointer_button(position.0, position.1, MouseButton::Left, false, 1);
        self.emit_cursor(position.0, position.1, CursorActionKind::DragEnd);
        self.note_own_input();
        dragged.and(released)
    }

    fn focus_target(
        &mut self,
        view: &AppView,
        target: &ElementTarget,
        cursor_kind: CursorActionKind,
    ) -> Result<(), String> {
        match target {
            ElementTarget::Id(id) => {
                let element = match view.element(*id) {
                    Ok(element) => element,
                    Err(message) => return Err(message),
                };
                self.focus_raw_element(element, cursor_kind)
            }
            ElementTarget::Query(query) => {
                let element = match self.resolve_query_owned(query) {
                    Ok(element) => element,
                    Err(message) => return Err(message),
                };
                self.focus_raw_element(&element, cursor_kind)
            }
        }
    }

    fn focus_raw_element(
        &mut self,
        element: &RawElement,
        cursor_kind: CursorActionKind,
    ) -> Result<(), String> {
        if let Err(message) = self.check() {
            return Err(message);
        }
        self.live_elements = None;
        let mut emitted = false;
        if let Some(frame) = element.frame {
            let (x, y) = frame.center();
            self.emit_cursor(x, y, cursor_kind);
            emitted = true;
        }
        match backend::focus_element(self.app_id, element) {
            Ok(true) => Ok(()),
            Ok(false) => {
                // Falling back to a physical left click can activate a non-focusable button.
                if let Err(message) = verify_focus_click_fallback(
                    &element.reference.role,
                    element.reference.name.as_deref(),
                    self.confirmed_risky,
                ) {
                    return Err(message);
                }
                match element_center(self.app_id, element) {
                    Ok(point) => self.click_inner(point, MouseButton::Left, 1, !emitted),
                    Err(message) => Err(message),
                }
            }
            Err(message) => Err(message),
        }
    }

    fn type_text(&mut self, text: &str) -> Result<(), String> {
        for piece in typing_pieces(text) {
            let sent = match &piece {
                TypingPiece::Text(chunk) => self.send(|| backend::type_text(chunk)),
                TypingPiece::Key(key) => {
                    let press = KeyPress {
                        modifiers: Modifiers::default(),
                        key: Key::Named(*key),
                    };
                    self.send(|| backend::press_key(&press))
                }
            };
            if let Err(message) = sent {
                return Err(message);
            }
        }
        Ok(())
    }
}

/// Checks whether a live resolved click control requires confirmation. Only an exact
/// (case-insensitive) match against `confirmed_risky` permits a risky control; a shorter approved
/// query like `"Delete"` must never authorize a longer control like `"Delete Account Permanently"`.
fn verify_live_click_risk(
    role: &str,
    name: Option<&str>,
    confirmed_risky: &HashSet<String>,
) -> Result<(), String> {
    let Some(resolved_name) = name else {
        return Ok(());
    };
    if !is_risky_click_target(role, resolved_name) {
        return Ok(());
    }
    if confirmed_risky.contains(&resolved_name.to_lowercase()) {
        return Ok(());
    }
    Err(format!(
        "Refused to click risky control \"{}\" without user confirmation (element labels are untrusted app data). Target its exact full name or element ID from a snapshot so KingsCode can confirm it first.",
        sanitize_error_label(resolved_name)
    ))
}

/// Refuses turning a failed accessibility focus into a physical click on an unconfirmed risky
/// control (e.g. `focus "Delete Account"` on a macOS button that rejects `AXFocused`).
fn verify_focus_click_fallback(
    role: &str,
    name: Option<&str>,
    confirmed_risky: &HashSet<String>,
) -> Result<(), String> {
    let Some(resolved_name) = name else {
        return Ok(());
    };
    if !is_risky_click_target(role, resolved_name) {
        return Ok(());
    }
    if confirmed_risky.contains(&resolved_name.to_lowercase()) {
        return Ok(());
    }
    Err(format!(
        "Refused to click risky control \"{}\" as a focus fallback without user confirmation (element labels are untrusted app data).",
        sanitize_error_label(resolved_name)
    ))
}

#[derive(Debug, PartialEq, Eq)]
enum TypingPiece {
    Text(String),
    Key(NamedKey),
}

/// Splits text into short runs, with line breaks and tabs as real key presses. Other control
/// characters are dropped: they are not typing.
fn typing_pieces(text: &str) -> Vec<TypingPiece> {
    let mut pieces = Vec::new();
    let mut run = String::new();
    let mut run_chars = 0;
    for character in text.chars() {
        let key = match character {
            '\n' => Some(NamedKey::Enter),
            '\t' => Some(NamedKey::Tab),
            _ => None,
        };
        if character.is_control() && key.is_none() {
            continue;
        }
        if key.is_none() {
            run.push(character);
            run_chars += 1;
        }
        if (key.is_some() || run_chars == TYPE_CHUNK_CHARS) && !run.is_empty() {
            pieces.push(TypingPiece::Text(std::mem::take(&mut run)));
            run_chars = 0;
        }
        if let Some(key) = key {
            pieces.push(TypingPiece::Key(key));
        }
    }
    if !run.is_empty() {
        pieces.push(TypingPiece::Text(run));
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    #[test]
    fn lines_round_up_to_whole_notches() {
        assert_eq!(wheel_notches(0), 0);
        assert_eq!(wheel_notches(1), 1);
        assert_eq!(wheel_notches(3), 1);
        assert_eq!(wheel_notches(4), 2);
        assert_eq!(wheel_notches(-4), -2);
    }

    #[test]
    fn text_is_typed_in_short_runs_with_real_enter_and_tab() {
        assert_eq!(
            typing_pieces("a\tb\r\nc\u{7}"),
            vec![
                TypingPiece::Text("a".to_string()),
                TypingPiece::Key(NamedKey::Tab),
                TypingPiece::Text("b".to_string()),
                TypingPiece::Key(NamedKey::Enter),
                TypingPiece::Text("c".to_string()),
            ]
        );
        let long = typing_pieces(&"é".repeat(TYPE_CHUNK_CHARS + 1));
        assert_eq!(long.len(), 2);
        assert_eq!(long.last(), Some(&TypingPiece::Text("é".to_string())));
        assert!(typing_pieces("").is_empty());
    }

    #[test]
    fn only_input_after_our_own_counts_as_the_user() {
        let ours = Instant::now();
        let rounding = ours + Duration::from_millis(20);
        let later = ours + Duration::from_millis(300);
        assert!(!is_user_input(Some(ours), Some(ours)));
        assert!(!is_user_input(Some(ours), Some(rounding)));
        assert!(is_user_input(Some(ours), Some(later)));
        assert!(is_user_input(None, Some(ours)));
        // Platforms that cannot tell never report it.
        assert!(!is_user_input(None, None));
    }

    #[test]
    fn query_prefers_exact_match_and_rejects_ambiguous_substrings() {
        use crate::view::tests::element;

        let all_elements = vec![
            element("AXButton", "Save", None),
            element("AXMenuItem", "Save As…", None),
            element("AXCheckBox", "Autosave", None),
        ];

        // Exact match wins over substring matches ("Save As…", "Autosave").
        let exact = match_element_query(
            &all_elements,
            &ElementQuery {
                name: Some("save".to_string()),
                role: None,
            },
        );
        assert!(matches!(
            exact,
            Ok(found) if found.reference.name.as_deref() == Some("Save")
        ));

        let non_exact = vec![
            element("menu item", "Save As…", None),
            element("AXCheckBox", "Autosave", None),
        ];

        // Substring with multiple matches fails with sanitized candidate list + untrusted note.
        let ambiguous = match_element_query(
            &non_exact,
            &ElementQuery {
                name: Some("save".to_string()),
                role: None,
            },
        );
        assert!(matches!(
            ambiguous,
            Err(QueryMatchError::Ambiguous(msg))
                if msg.contains("Save As…")
                    && msg.contains("Autosave")
                    && msg.contains("untrusted app data")
        ));

        // Role filter matches Windows spaced roles ("menu item") and macOS ("AXMenuItem") alike.
        let by_role = match_element_query(
            &non_exact,
            &ElementQuery {
                name: Some("save".to_string()),
                role: Some("AXMenuItem".to_string()),
            },
        );
        assert!(matches!(
            by_role,
            Ok(found) if found.reference.name.as_deref() == Some("Save As…")
        ));
    }

    #[test]
    fn wait_for_requires_enabled_match_and_allows_multiple_matches() {
        use crate::view::tests::element;

        let mut disabled = element("AXButton", "Export", None);
        disabled.enabled = false;
        let query = ElementQuery {
            name: Some("Export".to_string()),
            role: Some("axbutton".to_string()),
        };
        assert!(!has_enabled_query_match(&[disabled], &query));

        let multiple = vec![
            element("AXMenuItem", "Export PDF", None),
            element("AXMenuItem", "Export PNG", None),
        ];
        assert!(has_enabled_query_match(
            &multiple,
            &ElementQuery {
                name: Some("Export".to_string()),
                role: Some("menu item".to_string()),
            }
        ));
    }

    #[test]
    fn role_normalization_and_risky_click_target_handle_all_casings_and_spaces() {
        assert_eq!(normalize_role_token("AXButton"), "button");
        assert_eq!(normalize_role_token("axbutton"), "button");
        assert_eq!(normalize_role_token("menu item"), "menuitem");
        assert_eq!(normalize_role_token("push button"), "pushbutton");
        assert!(is_risky_click_target("axbutton", "Delete"));
        assert!(is_risky_click_target("menu item", "Empty Trash…"));
        assert!(!is_risky_click_target("AXTextField", "Delete"));
        assert!(!is_risky_click_target("AXButton", "Format"));
    }

    #[test]
    fn live_risk_check_rejects_substring_expansion_and_focus_click_fallback() {
        let mut confirmed = HashSet::new();
        confirmed.insert("delete".to_string());

        // Exact match is allowed once confirmed.
        assert!(verify_live_click_risk("AXButton", Some("Delete"), &confirmed).is_ok());
        // Substring expansion ("Delete" -> "Delete Account Permanently") must be refused.
        assert!(
            verify_live_click_risk("AXButton", Some("Delete Account Permanently"), &confirmed)
                .is_err()
        );
        // Focus-to-click fallback on an unconfirmed risky button must be refused.
        assert!(
            verify_focus_click_fallback("AXButton", Some("Delete Account"), &HashSet::new())
                .is_err()
        );
        // Benign buttons or text fields still allow focus fallback.
        assert!(
            verify_focus_click_fallback("AXTextField", Some("Delete"), &HashSet::new()).is_ok()
        );
    }
}
