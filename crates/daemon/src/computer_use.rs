//! Computer use on the machine running the daemon: its status, whether a thread's agent may use
//! it, and which apps the user approved.
//!
//! The operating system work lives in `kingscode-computer`. This module adds what only the
//! daemon knows: the user's settings, whether the daemon runs inside the desktop app, the
//! thread asking, and [`ComputerUse`], which holds the approvals and the one agent using the
//! computer. Settings (`computer.status`) and the agent tools (`computer_*`) both read it, so
//! they always agree.
//!
//! Approvals live in memory only. They end when the user takes them back or presses Stop, when
//! the thread is deleted, and when the app restarts.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use kingscode_computer::{AppView, CursorActionKind, CursorEvent};
use kingscode_protocol::{
    ComputerUseActivity, ComputerUseApproval, ComputerUseStatus, InteractionMode,
};
use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tracing::warn;

use crate::DaemonState;

/// Settings key of the switch in Settings → Computer use. Off unless the user turns it on.
pub const SETTING_KEY: &str = "computerUseEnabled";
/// Settings key of the app IDs the user blocked.
const BLOCKED_APPS_KEY: &str = "computerUseBlockedApps";
/// Settings key of the global shortcut that stops computer use.
pub const STOP_SHORTCUT_KEY: &str = "computerUseStopShortcut";
/// Settings only a caller that may approve computer use can change.
const PROTECTED_SETTINGS: [&str; 3] = [SETTING_KEY, BLOCKED_APPS_KEY, STOP_SHORTCUT_KEY];

/// Why computer use is unavailable when the daemon is not the desktop app's.
const NOT_IN_DESKTOP_APP: &str = "Computer use only works in the KingsCode desktop app.";

/// How long after its last action an agent still counts as using the computer.
const IDLE_RELEASE: Duration = Duration::from_secs(60);

/// Whether the user turned computer use on.
pub async fn is_enabled(state: &DaemonState) -> bool {
    state
        .background
        .ui_settings(&state.store)
        .await
        .bool(SETTING_KEY, false)
}

/// The app IDs the user blocked in Settings.
pub async fn blocked_apps(state: &DaemonState) -> Vec<String> {
    let settings = state.background.ui_settings(&state.store).await;
    match settings.value(BLOCKED_APPS_KEY).and_then(Value::as_array) {
        Some(apps) => apps
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        None => Vec::new(),
    }
}

/// Puts the current computer use settings back into `settings`, which a caller without the
/// computer use permission wants to save. Otherwise a paired device could unblock an app.
pub fn keep_protected_settings(settings: &mut Value, current: Option<&Value>) {
    let Value::Object(settings) = settings else {
        return;
    };
    for key in PROTECTED_SETTINGS {
        match current.and_then(|current| current.get(key)) {
            Some(value) => {
                settings.insert(key.to_string(), value.clone());
            }
            None => {
                settings.remove(key);
            }
        }
    }
}

/// Computer use status with the setting at `enabled`, without approvals or activity. A daemon
/// outside the desktop app reports it unsupported and checks no permissions, since the
/// operating system would grant them to whatever process launched it.
///
/// Asks the operating system, which can block: [`read_status`] does that off the runtime.
fn status(enabled: bool, runs_in_desktop_app: bool) -> ComputerUseStatus {
    let (unsupported_reason, permissions, limitation) = if !runs_in_desktop_app {
        (Some(NOT_IN_DESKTOP_APP.to_string()), Vec::new(), None)
    } else {
        match kingscode_computer::unsupported_reason() {
            Some(reason) => (Some(reason), Vec::new(), None),
            None => (
                None,
                kingscode_computer::permissions(),
                kingscode_computer::limitation(),
            ),
        }
    };
    ComputerUseStatus {
        enabled,
        supported: unsupported_reason.is_none(),
        unsupported_reason,
        platform: kingscode_computer::platform().to_string(),
        permissions,
        limitation,
        approvals: Vec::new(),
        activity: None,
    }
}

/// [`status`] with the current setting.
pub async fn read_status(state: &DaemonState) -> ComputerUseStatus {
    let enabled = is_enabled(state).await;
    let runs_in_desktop_app = state.runs_in_desktop_app;
    match tokio::task::spawn_blocking(move || status(enabled, runs_in_desktop_app)).await {
        Ok(status) => status,
        Err(err) => {
            warn!(error = %err, "checking computer use failed");
            let mut failed = status(enabled, false);
            failed.unsupported_reason = Some("Checking computer use failed.".to_string());
            failed
        }
    }
}

/// [`read_status`] plus the approvals and the agent using the computer, for Settings.
pub async fn settings_status(state: &DaemonState) -> ComputerUseStatus {
    let mut status = read_status(state).await;
    status.activity = state.computer_use.activity();
    for mut approval in state.computer_use.approvals() {
        if let Ok(thread) = state.store.get_thread(&approval.thread_id).await {
            approval.thread_title = thread.title;
            status.approvals.push(approval);
        }
    }
    status
}

/// Why an agent in a thread may not use computer use, or `None` when it may.
///
/// Missing operating system permissions do not withhold it: the `computer_status` tool reports
/// them so the agent can tell the user what to grant.
pub fn withheld_reason(
    status: &ComputerUseStatus,
    is_bot_chat: bool,
    interaction_mode: InteractionMode,
) -> Option<String> {
    if !status.enabled {
        return Some(
            "Computer use is off. The user can turn it on in Settings → Computer use.".to_string(),
        );
    }
    if let Some(reason) = &status.unsupported_reason {
        return Some(reason.clone());
    }
    // Bots run unattended on schedules, with nobody watching the screen.
    if is_bot_chat {
        return Some("Computer use is not available in bot chats.".to_string());
    }
    if interaction_mode == InteractionMode::Plan {
        return Some("Computer use is not available in Plan mode.".to_string());
    }
    None
}

/// Ends what is going on now: the running action stops before its next click or key, the
/// thread loses its approvals, and its turn is interrupted. Returns whether anything was.
pub async fn stop(state: &DaemonState) -> bool {
    let Some(thread_id) = state.computer_use.stop_active() else {
        return false;
    };
    if let Err(err) = state.agent_manager.interrupt_turn(&thread_id).await {
        warn!(error = %err, "failed to interrupt the turn using the computer");
    }
    true
}

/// How long an approval lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalLength {
    Thread,
    Turn,
}

/// What the user chose on an approval card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow(ApprovalLength),
    Deny,
}

/// Whether a thread may use an app now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Approved,
    /// The user must be asked, and may choose approvals up to this length.
    Ask(ApprovalLength),
    /// The user pressed Stop during this turn.
    Stopped,
}

struct Approval {
    capture: Arc<kingscode_computer::CaptureSession>,
    app_name: String,
    /// The turn it ends with; `None` for the whole thread.
    turn_id: Option<String>,
}

#[derive(Default)]
struct ThreadAccess {
    authorized_turn: Option<String>,
    approvals: HashMap<String, Approval>,
    /// The last snapshot of each app. Actions name elements and points of it.
    views: HashMap<String, Arc<AppView>>,
    /// The most recent snapshot that actually captured accessibility elements, kept across
    /// `screenshot`-only captures so stable element IDs do not renumber.
    last_element_views: HashMap<String, Arc<AppView>>,
    /// Next monotonic element ID per app so stale IDs from older snapshots never collide with new
    /// elements across snapshots in this thread.
    next_element_ids: HashMap<String, usize>,
    /// A message reached the thread that nobody allowed to approve computer use wrote: from a
    /// paired device without the permission, another agent, or an automation. Approvals then
    /// last one turn, so such a message cannot make use of one given before.
    has_untrusted_messages: bool,
    /// The turn in which the user pressed Stop.
    stopped_turn_id: Option<String>,
    /// Held during a tool call, so calls an agent makes at the same time run one by one.
    calls: Arc<tokio::sync::Mutex<()>>,
}

struct PendingApproval {
    thread_id: String,
    /// The turn that asked; the card closes when that turn ends.
    turn_id: String,
    reply: oneshot::Sender<Decision>,
}

struct Active {
    thread_id: String,
    turn_id: String,
    stop: Arc<AtomicBool>,
    /// Changes with every tool call, so a timer knows whether it is still the latest.
    call: u64,
}

#[derive(Default)]
struct Inner {
    threads: HashMap<String, ThreadAccess>,
    pending: HashMap<String, PendingApproval>,
    active: Option<Active>,
    calls: u64,
}

/// Ownership token returned by [`ComputerUse::begin`] for one active tool call.
/// Prevents a stopped or unwinding call from clearing a later chat's step label, cursor, or
/// active computer-use session.
#[derive(Clone)]
pub struct ComputerUseLease {
    call: u64,
    stop: Arc<AtomicBool>,
}

impl ComputerUseLease {
    /// Monotonic call generation that uniquely identifies this active lease.
    pub fn call(&self) -> u64 {
        self.call
    }

    /// Flag that flips to `true` when this call must stop immediately.
    pub fn stop(&self) -> &Arc<AtomicBool> {
        &self.stop
    }
}

/// Latest visual cursor position and action emitted by an active computer-use agent.
#[derive(Debug, Clone, PartialEq)]
pub struct ComputerUseCursor {
    /// Monotonic counter so consecutive actions at the exact same coordinates still trigger a new
    /// click animation in the desktop overlay.
    pub seq: u64,
    pub x: f64,
    pub y: f64,
    pub kind: CursorActionKind,
    pub agent_name: String,
}

/// The approvals, open approval cards, and the one agent using the computer.
pub struct ComputerUse {
    inner: Mutex<Inner>,
    activity: watch::Sender<Option<ComputerUseActivity>>,
    /// Live step description for the Stop bar, kept separate from `activity` so updating it never
    /// triggers the Stop bar readiness handshake or re-registers the global shortcut.
    step_label: watch::Sender<Option<String>>,
    /// Live screen-space cursor cue for the desktop visual cursor overlay, kept separate from
    /// `activity` so pointer motion never disrupts the Stop bar or global shortcut.
    cursor: watch::Sender<Option<ComputerUseCursor>>,
    cursor_seq: AtomicU64,
    indicator_ready: watch::Sender<bool>,
}

impl Default for ComputerUse {
    fn default() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            activity: watch::Sender::new(None),
            step_label: watch::Sender::new(None),
            cursor: watch::Sender::new(None),
            cursor_seq: AtomicU64::new(0),
            indicator_ready: watch::Sender::new(false),
        }
    }
}

impl ComputerUse {
    /// Record the exact turn started by an authorized user. Background and queued
    /// turns do not inherit the previous caller's authority.
    pub fn authorize_turn(&self, thread_id: &str, turn_id: &str) {
        let mut inner = self.inner.lock();
        let thread = inner.threads.entry(thread_id.to_owned()).or_default();
        thread.authorized_turn = Some(turn_id.to_owned());
        thread.views.clear();
        thread.last_element_views.clear();
    }

    /// An absent caller or stale turn is never authorized.
    pub fn is_authorized(&self, thread_id: &str, turn_id: Option<&str>) -> bool {
        let inner = self.inner.lock();
        turn_id.is_some()
            && inner.threads.get(thread_id).is_some_and(|thread| {
                thread.authorized_turn.as_deref() == turn_id
                    && thread.stopped_turn_id.as_deref() != turn_id
            })
    }

    /// The desktop acknowledges that the Stop control is visible.
    pub fn set_indicator_ready(&self, ready: bool) {
        self.indicator_ready.send_replace(ready);
    }

    /// Fail closed when the desktop cannot show the Stop control.
    pub async fn wait_for_indicator(&self) -> bool {
        let mut ready = self.indicator_ready.subscribe();
        matches!(
            tokio::time::timeout(Duration::from_secs(5), ready.wait_for(|shown| *shown)).await,
            Ok(Ok(_))
        )
    }

    /// Cancel active work immediately when its approval is removed by Settings.
    pub fn apply_settings(&self, settings: &Value) {
        let enabled = settings.get(SETTING_KEY).and_then(Value::as_bool) == Some(true);
        let blocked: Vec<_> = settings
            .get(BLOCKED_APPS_KEY)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let mut inner = self.inner.lock();
        let mut stop = false;
        let active = inner.active.as_ref().map(|active| active.thread_id.clone());
        for (id, thread) in &mut inner.threads {
            let previous = thread.approvals.len();
            thread.approvals.retain(|app, _| {
                enabled && kingscode_computer::blocked_reason(app, &blocked).is_none()
            });
            thread
                .views
                .retain(|app, _| thread.approvals.contains_key(app));
            thread
                .last_element_views
                .retain(|app, _| thread.approvals.contains_key(app));
            if active.as_ref() == Some(id) && previous != thread.approvals.len() {
                stop = true;
            }
        }
        if !enabled {
            inner.pending.clear();
        }
        if stop && let Some(id) = active {
            self.stop_if_active(&mut inner, &id);
        }
    }

    /// Follows which agent is using which app, for the desktop app's Stop bar.
    pub fn subscribe_activity(&self) -> watch::Receiver<Option<ComputerUseActivity>> {
        self.activity.subscribe()
    }

    /// The agent using the computer and the app it uses, or `None` when no agent is.
    pub fn activity(&self) -> Option<ComputerUseActivity> {
        self.activity.borrow().clone()
    }

    /// Follows the current sanitized step summary for the Stop bar without altering `activity`.
    pub fn subscribe_step_label(&self) -> watch::Receiver<Option<String>> {
        self.step_label.subscribe()
    }

    /// Returns the current sanitized step summary displayed on the Stop bar.
    pub fn step_label(&self) -> Option<String> {
        self.step_label.borrow().clone()
    }

    /// Updates the current sanitized step summary displayed on the Stop bar only if `call` still
    /// owns the active computer-use session.
    pub fn set_step_label_for(&self, call: u64, label: Option<String>) {
        let inner = self.inner.lock();
        if !inner
            .active
            .as_ref()
            .is_some_and(|active| active.call == call)
        {
            return;
        }
        self.set_step_label_unchecked(label);
    }

    fn set_step_label_unchecked(&self, label: Option<String>) {
        self.step_label.send_if_modified(|current| {
            if *current == label {
                false
            } else {
                *current = label;
                true
            }
        });
    }

    /// Follows live visual cursor cues emitted while an agent operates an app.
    pub fn subscribe_cursor(&self) -> watch::Receiver<Option<ComputerUseCursor>> {
        self.cursor.subscribe()
    }

    /// Publishes a live screen-space cursor cue only if `call` still owns the active session,
    /// without disturbing `activity`. Ignores late cues after `clear_active` or chat takeover.
    pub fn set_cursor_for(&self, call: u64, event: CursorEvent, agent_name: &str) {
        if !event.x.is_finite() || !event.y.is_finite() {
            return;
        }
        let inner = self.inner.lock();
        if !inner
            .active
            .as_ref()
            .is_some_and(|active| active.call == call)
        {
            return;
        }
        let seq = self.cursor_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let next = ComputerUseCursor {
            seq,
            x: event.x,
            y: event.y,
            kind: event.kind,
            agent_name: agent_name.to_string(),
        };
        self.cursor.send_replace(Some(next));
    }

    /// Hides the visual cursor overlay.
    pub fn clear_cursor(&self) {
        self.cursor.send_if_modified(|current| current.take().is_some());
    }

    /// The lock that puts one thread's tool calls in order.
    pub fn call_lock(&self, thread_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut inner = self.inner.lock();
        Arc::clone(
            &inner
                .threads
                .entry(thread_id.to_string())
                .or_default()
                .calls,
        )
    }

    /// Whether `thread_id` may use the app in `turn_id`.
    pub fn access(&self, thread_id: &str, turn_id: &str, app_id: &str) -> Access {
        let inner = self.inner.lock();
        let Some(thread) = inner.threads.get(thread_id) else {
            return Access::Ask(ApprovalLength::Thread);
        };
        if thread.stopped_turn_id.as_deref() == Some(turn_id) {
            return Access::Stopped;
        }
        if let Some(approval) = thread.approvals.get(app_id)
            && approval
                .turn_id
                .as_deref()
                .is_none_or(|approved| approved == turn_id)
        {
            return Access::Approved;
        }
        Access::Ask(if thread.has_untrusted_messages {
            ApprovalLength::Turn
        } else {
            ApprovalLength::Thread
        })
    }

    /// Records an approval the user gave.
    pub fn approve(
        &self,
        thread_id: &str,
        turn_id: &str,
        app_id: &str,
        app_name: &str,
        length: ApprovalLength,
    ) {
        let mut inner = self.inner.lock();
        let thread = inner.threads.entry(thread_id.to_string()).or_default();
        if thread.authorized_turn.as_deref() != Some(turn_id)
            || thread.stopped_turn_id.as_deref() == Some(turn_id)
        {
            return;
        }
        // An untrusted message may have arrived while the card was open.
        let lasts_for_thread = length == ApprovalLength::Thread && !thread.has_untrusted_messages;
        thread.approvals.insert(
            app_id.to_string(),
            Approval {
                capture: Arc::default(),
                app_name: app_name.to_string(),
                turn_id: if lasts_for_thread {
                    None
                } else {
                    Some(turn_id.to_string())
                },
            },
        );
    }

    /// The display name recorded when `app_id` was approved for `thread_id`.
    pub fn approved_app_name(&self, thread_id: &str, app_id: &str) -> Option<String> {
        self.inner
            .lock()
            .threads
            .get(thread_id)
            .and_then(|thread| thread.approvals.get(app_id))
            .map(|approval| approval.app_name.clone())
    }

    /// Scope the OS sharing session to this specific grant, even across turns.
    pub fn capture_session(
        &self,
        thread_id: &str,
        app_id: &str,
    ) -> Option<Arc<kingscode_computer::CaptureSession>> {
        self.inner
            .lock()
            .threads
            .get(thread_id)
            .and_then(|thread| thread.approvals.get(app_id))
            .map(|approval| Arc::clone(&approval.capture))
    }

    /// Takes an approval back. An action running in that app stops.
    pub fn revoke(&self, thread_id: &str, app_id: &str) {
        let mut inner = self.inner.lock();
        if let Some(thread) = inner.threads.get_mut(thread_id) {
            thread.approvals.remove(app_id);
            thread.views.remove(app_id);
            thread.last_element_views.remove(app_id);
        }
        self.stop_if_active(&mut inner, thread_id);
    }

    /// Every approval, without thread titles.
    pub(crate) fn approvals(&self) -> Vec<ComputerUseApproval> {
        let inner = self.inner.lock();
        let mut approvals: Vec<ComputerUseApproval> = inner
            .threads
            .iter()
            .flat_map(|(thread_id, thread)| {
                thread
                    .approvals
                    .iter()
                    .map(|(app_id, approval)| ComputerUseApproval {
                        thread_id: thread_id.clone(),
                        thread_title: String::new(),
                        app_id: app_id.clone(),
                        app_name: approval.app_name.clone(),
                        this_turn_only: approval.turn_id.is_some(),
                    })
            })
            .collect();
        approvals.sort_by(|left, right| {
            (&left.thread_id, &left.app_name).cmp(&(&right.thread_id, &right.app_name))
        });
        approvals
    }

    /// Notes a message from someone who may not approve computer use: the thread's approvals
    /// end, and later ones last one turn.
    pub fn note_untrusted_message(&self, thread_id: &str) {
        let mut inner = self.inner.lock();
        let thread = inner.threads.entry(thread_id.to_string()).or_default();
        thread.has_untrusted_messages = true;
        thread.authorized_turn = None;
        thread.approvals.clear();
        thread.views.clear();
        thread.last_element_views.clear();
        inner
            .pending
            .retain(|_, pending| pending.thread_id != thread_id);
        self.stop_if_active(&mut inner, thread_id);
    }

    /// Opens an approval card for `turn_id`; the answer arrives on the returned channel.
    pub fn ask(
        &self,
        thread_id: &str,
        turn_id: &str,
        request_id: &str,
    ) -> oneshot::Receiver<Decision> {
        let (reply, answer) = oneshot::channel();
        self.inner.lock().pending.insert(
            request_id.to_string(),
            PendingApproval {
                thread_id: thread_id.to_string(),
                turn_id: turn_id.to_string(),
                reply,
            },
        );
        answer
    }

    /// Whether `request_id` is an open approval card of `thread_id`.
    pub fn is_pending(&self, thread_id: &str, request_id: &str) -> bool {
        self.inner
            .lock()
            .pending
            .get(request_id)
            .is_some_and(|pending| pending.thread_id == thread_id)
    }

    /// Hands the user's decision to the waiting tool call.
    pub fn answer(&self, request_id: &str, decision: Decision) {
        let pending = self.inner.lock().pending.remove(request_id);
        if let Some(pending) = pending {
            // The agent may have stopped waiting meanwhile.
            let _ = pending.reply.send(decision);
        }
    }

    /// Forgets a card that closed without an answer.
    pub fn forget_request(&self, request_id: &str) {
        self.inner.lock().pending.remove(request_id);
    }

    /// Makes a thread the one using the computer. The returned lease holds the call generation
    /// and a stop flag that turns true when its action must stop.
    ///
    /// # Errors
    /// When another thread is using the computer. The message names it, for the agent to read.
    pub fn begin(
        &self,
        turn_id: &str,
        app_id: &str,
        activity: ComputerUseActivity,
    ) -> Result<ComputerUseLease, String> {
        let mut inner = self.inner.lock();
        // Check and claim under the same lock so a simultaneous Stop or revoke wins.
        let authorized = inner
            .threads
            .get(&activity.thread_id)
            .is_some_and(|thread| {
                thread.authorized_turn.as_deref() == Some(turn_id)
                    && thread.stopped_turn_id.as_deref() != Some(turn_id)
                    && thread.approvals.get(app_id).is_some_and(|approval| {
                        approval.turn_id.as_deref().is_none_or(|id| id == turn_id)
                    })
            });
        if !authorized {
            return Err("This turn no longer has permission to use the app.".to_string());
        }
        inner.calls += 1;
        let call = inner.calls;
        let stop = match &mut inner.active {
            Some(active) if active.thread_id != activity.thread_id => {
                let holder = match self.activity.borrow().as_ref() {
                    Some(holder) => format!("{} in another chat", holder.agent_name),
                    None => "Another chat".to_string(),
                };
                return Err(format!(
                    "{holder} is using the computer. Try again when it is done."
                ));
            }
            Some(active) if active.turn_id == turn_id => {
                active.call = call;
                Arc::clone(&active.stop)
            }
            _ => {
                let stop = Arc::new(AtomicBool::new(false));
                inner.active = Some(Active {
                    thread_id: activity.thread_id.clone(),
                    turn_id: turn_id.to_string(),
                    stop: Arc::clone(&stop),
                    call,
                });
                stop
            }
        };
        self.activity.send_if_modified(|current| {
            let is_new = current.as_ref() != Some(&activity);
            if is_new {
                self.set_indicator_ready(false);
            }
            *current = Some(activity);
            is_new
        });
        Ok(ComputerUseLease { call, stop })
    }

    /// Lets go of the computer unless something happened after `call`.
    fn release_after(&self, call: u64) {
        let mut inner = self.inner.lock();
        if inner
            .active
            .as_ref()
            .is_some_and(|active| active.call == call)
        {
            self.clear_active(&mut inner);
        }
    }

    fn clear_active(&self, inner: &mut Inner) {
        // Always signal the outgoing session's stop flag so no background action can continue
        // after losing its visible Stop bar and exclusive ownership.
        if let Some(active) = inner.active.take() {
            active.stop.store(true, Ordering::SeqCst);
        }
        // Releasing can wait on a Wayland portal call for seconds. Callers hold `inner` on the
        // async runtime, and the stop flag already halts the action, so release elsewhere.
        std::thread::spawn(kingscode_computer::release);
        self.set_indicator_ready(false);
        self.set_step_label_unchecked(None);
        self.clear_cursor();
        self.activity
            .send_if_modified(|current| current.take().is_some());
    }

    fn stop_if_active(&self, inner: &mut Inner, thread_id: &str) -> bool {
        match &inner.active {
            Some(active) if active.thread_id == thread_id => {
                self.clear_active(inner);
                true
            }
            _ => false,
        }
    }

    /// Stops the agent using the computer and takes its thread's approvals back. Returns the
    /// thread, or `None` when no agent was.
    fn stop_active(&self) -> Option<String> {
        let mut inner = self.inner.lock();
        let (thread_id, turn_id) = match &inner.active {
            Some(active) => (active.thread_id.clone(), active.turn_id.clone()),
            None => return None,
        };
        self.stop_if_active(&mut inner, &thread_id);
        // Close any open approval or action-confirmation cards for this thread immediately so
        // pressing Stop never leaves a card waiting until APPROVAL_TIMEOUT.
        inner
            .pending
            .retain(|_, pending| pending.thread_id != thread_id);
        let thread = inner.threads.entry(thread_id.clone()).or_default();
        thread.approvals.clear();
        thread.views.clear();
        thread.last_element_views.clear();
        thread.stopped_turn_id = Some(turn_id);
        Some(thread_id)
    }

    /// Keeps the latest snapshot of an app for the thread and advances its stable element ID
    /// counter. The view lasts until the thread's turn ends or a new authorized turn starts.
    pub fn set_view_with_next_id(
        &self,
        thread_id: &str,
        app_id: &str,
        view: Arc<AppView>,
        next_id: usize,
    ) {
        let mut inner = self.inner.lock();
        let thread = inner.threads.entry(thread_id.to_string()).or_default();
        if view.elements_captured {
            thread
                .last_element_views
                .insert(app_id.to_string(), Arc::clone(&view));
        }
        thread.views.insert(app_id.to_string(), view);
        let entry = thread
            .next_element_ids
            .entry(app_id.to_string())
            .or_insert(0);
        if next_id > *entry {
            *entry = next_id;
        }
    }

    /// The thread's most recent snapshot of `app_id` that captured accessibility elements.
    pub fn last_element_view(&self, thread_id: &str, app_id: &str) -> Option<Arc<AppView>> {
        let inner = self.inner.lock();
        match inner.threads.get(thread_id) {
            Some(thread) => thread.last_element_views.get(app_id).cloned(),
            None => None,
        }
    }

    /// Next monotonic element ID to allocate for `app_id` in `thread_id`.
    pub fn next_element_id(&self, thread_id: &str, app_id: &str) -> usize {
        let inner = self.inner.lock();
        match inner
            .threads
            .get(thread_id)
            .and_then(|thread| thread.next_element_ids.get(app_id))
        {
            Some(next_id) => *next_id,
            None => 0,
        }
    }

    /// Keeps the latest snapshot of an app for the thread, which later actions refer to. It
    /// lasts until the thread's turn ends or a new authorized turn starts.
    pub fn set_view(&self, thread_id: &str, app_id: &str, view: Arc<AppView>) {
        let mut inner = self.inner.lock();
        let thread = inner.threads.entry(thread_id.to_string()).or_default();
        thread.views.insert(app_id.to_string(), view);
    }

    /// The thread's latest snapshot of an app, or `None` when it took none since its current
    /// turn was authorized.
    pub fn view(&self, thread_id: &str, app_id: &str) -> Option<Arc<AppView>> {
        let inner = self.inner.lock();
        match inner.threads.get(thread_id) {
            Some(thread) => thread.views.get(app_id).cloned(),
            None => None,
        }
    }

    /// Ends everything tied to one turn of a thread: its open cards, one-turn approvals,
    /// snapshots and running action. A later turn keeps its own, since the end of a turn can
    /// arrive after the next one started.
    pub fn end_turn(&self, thread_id: &str, turn_id: &str) {
        let mut inner = self.inner.lock();
        // Dropping a card's sender tells the waiting tool call.
        inner
            .pending
            .retain(|_, pending| pending.thread_id != thread_id || pending.turn_id != turn_id);
        let is_active_turn = inner
            .active
            .as_ref()
            .is_some_and(|active| active.turn_id == turn_id);
        if is_active_turn {
            self.stop_if_active(&mut inner, thread_id);
        }
        let Some(thread) = inner.threads.get_mut(thread_id) else {
            return;
        };
        thread
            .approvals
            .retain(|_, approval| approval.turn_id.as_deref() != Some(turn_id));
        if thread.authorized_turn.as_deref() == Some(turn_id) {
            thread.authorized_turn = None;
            thread.views.clear();
            thread.last_element_views.clear();
        }
    }

    /// The turns that hold authorization, open cards or the computer, for checking which ended
    /// when turn-end events were missed.
    pub fn tracked_turns(&self) -> Vec<(String, String)> {
        let inner = self.inner.lock();
        let mut turns: Vec<(String, String)> = inner
            .threads
            .iter()
            .filter_map(|(thread_id, thread)| {
                thread
                    .authorized_turn
                    .clone()
                    .map(|turn_id| (thread_id.clone(), turn_id))
            })
            .chain(
                inner
                    .pending
                    .values()
                    .map(|pending| (pending.thread_id.clone(), pending.turn_id.clone())),
            )
            .chain(
                inner
                    .active
                    .as_ref()
                    .map(|active| (active.thread_id.clone(), active.turn_id.clone())),
            )
            .collect();
        turns.sort();
        turns.dedup();
        turns
    }

    /// Forgets a deleted thread.
    pub fn forget_thread(&self, thread_id: &str) {
        let mut inner = self.inner.lock();
        inner
            .pending
            .retain(|_, pending| pending.thread_id != thread_id);
        self.stop_if_active(&mut inner, thread_id);
        inner.threads.remove(thread_id);
    }
}

/// Lets go of the computer a while after `call` completed, unless another call started since.
/// Passing the completing call's exact generation prevents a stopped call from scheduling an idle
/// release against a different chat that took over meanwhile.
pub fn release_when_idle_for(state: &Arc<DaemonState>, call: u64) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        tokio::time::sleep(IDLE_RELEASE).await;
        state.computer_use.release_after(call);
    });
}

#[cfg(test)]
mod tests {
    use kingscode_protocol::{ComputerUseActivity, ComputerUseStatus, InteractionMode};
    use serde_json::json;

    use super::*;

    fn supported(enabled: bool) -> ComputerUseStatus {
        ComputerUseStatus {
            enabled,
            supported: true,
            unsupported_reason: None,
            platform: "macos".to_string(),
            permissions: Vec::new(),
            limitation: None,
            approvals: Vec::new(),
            activity: None,
        }
    }

    fn activity(thread_id: &str) -> ComputerUseActivity {
        ComputerUseActivity {
            thread_id: thread_id.to_string(),
            agent_name: "Codex".to_string(),
            app_name: "Notes".to_string(),
        }
    }

    fn begin(computer: &ComputerUse, thread_id: &str) -> ComputerUseLease {
        computer.authorize_turn(thread_id, "turn");
        computer.approve(thread_id, "turn", "notes", "Notes", ApprovalLength::Thread);
        match computer.begin("turn", "notes", activity(thread_id)) {
            Ok(lease) => lease,
            Err(message) => panic!("{thread_id} must get the computer: {message}"),
        }
    }

    #[test]
    fn offered_when_enabled_supported_and_an_ordinary_chat() {
        assert_eq!(
            withheld_reason(&supported(true), false, InteractionMode::Default),
            None
        );
    }

    #[test]
    fn withheld_while_the_setting_is_off() {
        let reason = withheld_reason(&supported(false), false, InteractionMode::Default);
        assert!(matches!(reason, Some(text) if text.contains("Settings → Computer use")));
    }

    #[test]
    fn withheld_where_unsupported_with_the_platform_reason() {
        let mut unsupported = supported(true);
        unsupported.supported = false;
        unsupported.unsupported_reason = Some("Needs macOS 14.".to_string());
        assert_eq!(
            withheld_reason(&unsupported, false, InteractionMode::Default),
            Some("Needs macOS 14.".to_string())
        );
    }

    #[test]
    fn withheld_from_bot_chats_and_plan_mode() {
        assert!(withheld_reason(&supported(true), true, InteractionMode::Default).is_some());
        assert!(withheld_reason(&supported(true), false, InteractionMode::Plan).is_some());
    }

    #[test]
    fn a_daemon_outside_the_desktop_app_is_unsupported_and_checks_no_permissions() {
        let headless = status(true, false);
        assert!(!headless.supported);
        assert!(headless.permissions.is_empty());
        assert!(matches!(
            withheld_reason(&headless, false, InteractionMode::Default),
            Some(text) if text.contains("desktop app")
        ));
    }

    #[test]
    fn only_the_turn_started_by_a_trusted_caller_can_operate() {
        let computer = ComputerUse::default();
        assert!(!computer.is_authorized("a", None));
        computer.authorize_turn("a", "turn");
        assert!(computer.is_authorized("a", Some("turn")));
        assert!(!computer.is_authorized("a", Some("next")));
        assert!(!computer.is_authorized("b", Some("turn")));
        let lease = begin(&computer, "a");
        computer.note_untrusted_message("a");
        assert!(lease.stop().load(Ordering::SeqCst));
        assert!(!computer.is_authorized("a", Some("turn")));
    }

    #[test]
    fn approvals_cover_one_app_for_the_thread_or_the_turn() {
        let computer = ComputerUse::default();
        computer.authorize_turn("a", "turn");
        let ask = Access::Ask(ApprovalLength::Thread);
        assert_eq!(computer.access("a", "turn", "notes"), ask);
        computer.approve("a", "turn", "notes", "Notes", ApprovalLength::Thread);
        computer.approve("a", "turn", "mail", "Mail", ApprovalLength::Turn);
        assert_eq!(computer.access("a", "next", "notes"), Access::Approved);
        assert_eq!(computer.access("a", "turn", "mail"), Access::Approved);
        assert_eq!(computer.access("a", "next", "mail"), ask);
        assert_eq!(computer.access("b", "turn", "notes"), ask);

        computer.end_turn("a", "turn");
        assert_eq!(computer.approvals().len(), 1);
        computer.revoke("a", "notes");
        assert_eq!(computer.access("a", "turn", "notes"), ask);
    }

    #[test]
    fn an_untrusted_message_ends_approvals_and_limits_later_ones_to_a_turn() {
        let computer = ComputerUse::default();
        computer.authorize_turn("a", "turn");
        computer.approve("a", "turn", "notes", "Notes", ApprovalLength::Thread);
        computer.note_untrusted_message("a");
        assert_eq!(
            computer.access("a", "turn", "notes"),
            Access::Ask(ApprovalLength::Turn)
        );
        // A late answer must not restore access. A fresh authorized turn can ask again.
        computer.approve("a", "turn", "notes", "Notes", ApprovalLength::Thread);
        assert!(computer.approvals().is_empty());
        computer.authorize_turn("a", "turn");
        computer.approve("a", "turn", "notes", "Notes", ApprovalLength::Thread);
        assert_eq!(computer.access("a", "turn", "notes"), Access::Approved);
        assert_eq!(
            computer.access("a", "next", "notes"),
            Access::Ask(ApprovalLength::Turn)
        );
    }

    #[test]
    fn one_thread_uses_the_computer_at_a_time() {
        let computer = ComputerUse::default();
        begin(&computer, "a");
        begin(&computer, "a");
        computer.authorize_turn("b", "turn");
        computer.approve("b", "turn", "notes", "Notes", ApprovalLength::Thread);
        let refused = computer.begin("turn", "notes", activity("b"));
        assert!(matches!(refused, Err(message) if message.contains("Codex in another chat")));
        computer.end_turn("a", "turn");
        begin(&computer, "b");
        assert_eq!(computer.activity(), Some(activity("b")));
    }

    #[test]
    fn the_computer_is_let_go_only_when_nothing_happened_since() {
        let computer = ComputerUse::default();
        let first = begin(&computer, "a");
        let second = begin(&computer, "a");
        computer.release_after(first.call());
        assert!(computer.activity().is_some());
        assert!(!second.stop().load(Ordering::SeqCst));
        computer.release_after(second.call());
        assert_eq!(computer.activity(), None);
        assert!(second.stop().load(Ordering::SeqCst));
    }

    #[test]
    fn changing_settings_stops_input_and_prevents_reacquiring_the_app() {
        for settings in [
            json!({}),
            json!({"computerUseEnabled":true,"computerUseBlockedApps":["notes"]}),
        ] {
            let computer = ComputerUse::default();
            let lease = begin(&computer, "a");
            computer.apply_settings(&settings);
            assert!(lease.stop().load(Ordering::SeqCst));
            assert!(computer.begin("turn", "notes", activity("a")).is_err());
        }
    }

    #[test]
    fn stop_ends_the_action_and_the_turns_access() {
        let computer = ComputerUse::default();
        assert_eq!(computer.stop_active(), None);
        computer.approve("a", "turn", "notes", "Notes", ApprovalLength::Thread);
        let lease = begin(&computer, "a");
        assert_eq!(computer.stop_active(), Some("a".to_string()));
        assert!(lease.stop().load(Ordering::SeqCst));
        assert_eq!(computer.activity(), None);
        assert_eq!(computer.access("a", "turn", "notes"), Access::Stopped);
        assert_eq!(
            computer.access("a", "next", "notes"),
            Access::Ask(ApprovalLength::Thread)
        );
    }

    #[test]
    fn a_card_is_answered_once_and_ends_with_the_turn() {
        let computer = ComputerUse::default();
        let mut answered = computer.ask("a", "turn", "card");
        assert!(computer.is_pending("a", "card"));
        assert!(!computer.is_pending("b", "card"));
        computer.answer("card", Decision::Deny);
        assert_eq!(answered.try_recv(), Ok(Decision::Deny));
        assert!(!computer.is_pending("a", "card"));

        let mut ended = computer.ask("a", "turn", "other");
        computer.end_turn("a", "turn");
        assert_eq!(ended.try_recv(), Err(oneshot::error::TryRecvError::Closed));
    }

    #[test]
    fn a_late_end_of_an_earlier_turn_leaves_the_next_turn_alone() {
        let computer = ComputerUse::default();
        computer.authorize_turn("a", "first");
        computer.approve("a", "first", "mail", "Mail", ApprovalLength::Turn);
        computer.authorize_turn("a", "second");
        computer.approve("a", "second", "notes", "Notes", ApprovalLength::Turn);
        let mut card = computer.ask("a", "second", "card");
        let lease = match computer.begin("second", "notes", activity("a")) {
            Ok(lease) => lease,
            Err(message) => panic!("the second turn must get the computer: {message}"),
        };

        computer.end_turn("a", "first");
        assert!(computer.is_authorized("a", Some("second")));
        assert_eq!(computer.access("a", "second", "notes"), Access::Approved);
        assert_eq!(
            computer.access("a", "second", "mail"),
            Access::Ask(ApprovalLength::Thread)
        );
        assert!(computer.is_pending("a", "card"));
        assert!(!lease.stop().load(Ordering::SeqCst));
        assert_eq!(
            computer.tracked_turns(),
            vec![("a".to_string(), "second".to_string())]
        );

        computer.end_turn("a", "second");
        assert!(!computer.is_authorized("a", Some("second")));
        assert!(lease.stop().load(Ordering::SeqCst));
        assert_eq!(card.try_recv(), Err(oneshot::error::TryRecvError::Closed));
        assert!(computer.tracked_turns().is_empty());
    }

    #[test]
    fn callers_without_the_permission_cannot_change_computer_use_settings() {
        let current = json!({ "computerUseEnabled": true, "computerUseBlockedApps": ["mail"] });
        let mut saved = json!({
            "theme": "dark",
            "computerUseBlockedApps": [],
            "computerUseStopShortcut": "F1",
        });
        keep_protected_settings(&mut saved, Some(&current));
        assert_eq!(
            saved,
            json!({
                "theme": "dark",
                "computerUseEnabled": true,
                "computerUseBlockedApps": ["mail"],
            })
        );
    }

    #[test]
    fn step_label_updates_without_disturbing_activity_or_readiness_and_clears_on_stop() {
        let computer = ComputerUse::default();
        let lease = begin(&computer, "a");
        computer.set_indicator_ready(true);
        let mut activity_rx = computer.subscribe_activity();
        let mut step_rx = computer.subscribe_step_label();
        let _ = activity_rx.borrow_and_update();
        let _ = step_rx.borrow_and_update();

        computer.set_step_label_for(lease.call(), Some("Clicking \"Save\"".to_string()));
        assert!(!matches!(activity_rx.has_changed(), Ok(true)));
        assert!(matches!(step_rx.has_changed(), Ok(true)));
        assert_eq!(
            step_rx.borrow_and_update().as_deref(),
            Some("Clicking \"Save\"")
        );

        let mut pending_card = computer.ask("a", "turn", "confirm-card");
        let mut cursor_rx = computer.subscribe_cursor();
        let _ = cursor_rx.borrow_and_update();
        computer.set_cursor_for(
            lease.call(),
            CursorEvent {
                x: 120.0,
                y: 240.0,
                kind: CursorActionKind::Click,
            },
            "Codex",
        );
        assert!(!matches!(activity_rx.has_changed(), Ok(true)));
        assert!(matches!(cursor_rx.has_changed(), Ok(true)));
        let first_seq = cursor_rx.borrow_and_update().as_ref().map(|c| c.seq);
        assert_eq!(first_seq, Some(1));

        assert_eq!(computer.stop_active(), Some("a".to_string()));
        assert_eq!(step_rx.borrow_and_update().as_deref(), None);
        assert_eq!(cursor_rx.borrow_and_update().as_ref(), None);
        assert_eq!(
            pending_card.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        );
    }

    #[test]
    fn unwinding_stopped_chat_cannot_clear_or_release_another_chats_active_session() {
        let computer = ComputerUse::default();
        let lease_a = begin(&computer, "a");
        assert_eq!(computer.stop_active(), Some("a".to_string()));

        // Chat B acquires computer use before Chat A finishes unwinding its confirmation card.
        let lease_b = begin(&computer, "b");
        computer.set_step_label_for(lease_b.call(), Some("Clicking \"Export\"".to_string()));
        computer.set_cursor_for(
            lease_b.call(),
            CursorEvent {
                x: 50.0,
                y: 60.0,
                kind: CursorActionKind::Click,
            },
            "Codex",
        );

        // Chat A unwinds using its own call generation: none of its cleanup may disturb Chat B.
        computer.set_step_label_for(lease_a.call(), None);
        computer.set_cursor_for(
            lease_a.call(),
            CursorEvent {
                x: 999.0,
                y: 999.0,
                kind: CursorActionKind::Click,
            },
            "Stale",
        );
        computer.release_after(lease_a.call());

        assert_eq!(computer.activity(), Some(activity("b")));
        assert_eq!(
            computer.step_label().as_deref(),
            Some("Clicking \"Export\"")
        );
        let cursor = computer.subscribe_cursor().borrow().clone();
        assert_eq!(cursor.as_ref().map(|c| c.x), Some(50.0));
        assert!(!lease_b.stop().load(Ordering::SeqCst));
    }
}
