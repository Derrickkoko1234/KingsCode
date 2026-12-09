//! Runs a bot once: pick a chat, send the run's prompt as an unattended turn, wait for it, then
//! record how it ended and tell the owner when the bot's notification policy asks for it.
//!
//! A turn runs on the bot's main model with its reasoning level. When that model is at its usage
//! limit the run moves to the bot's backup models in order, and may wait for a reset when all
//! of them are limited.
//!
//! [`start_bot_run`] only admits the run and records it as `running`; the turn itself continues in
//! the background so an RPC never waits on an agent. Every path through
//! [`drive_run`] finishes the run row, so a failed chat, a busy thread, or a failed turn ends as
//! `failed` rather than lingering as `running`.

use std::sync::Arc;
use std::time::Duration;

use kingscode_core::NewNotification;
use kingscode_protocol::{
    Bot, BotResultsTo, BotRun, BotRunStatus, BotRunsIn, NotificationAction, NotificationLevel,
    NotificationSourceKind, TaskModelSelection, Thread, ThreadStatus,
};

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::bot_preamble::{BotEvent, build_run_prompt, is_quiet_reply};

/// One wake-up to start: the bot, its prompt, where the work goes, and what woke it.
pub(crate) struct BotRunRequest {
    pub bot_id: String,
    pub prompt: String,
    pub runs_in: BotRunsIn,
    pub results_to: BotResultsTo,
    pub automation_id: Option<String>,
    pub event: Option<BotEvent>,
}

/// How the turn part of a run ended, before the run row is finished.
enum RunOutcome {
    /// The turn finished; this is the assistant's last message, empty when it had none.
    Replied(String),
    /// The run could not do its work; this text says why.
    Failed(String),
}

/// Starts a run and returns it as soon as it is recorded; the turn continues in the background.
pub(crate) async fn start_bot_run(
    state: &Arc<DaemonState>,
    request: BotRunRequest,
) -> Result<BotRun, String> {
    let home_root = crate::bot_home::bots_root(state.store.data_dir());
    let bot = match state.store.get_bot(&request.bot_id, &home_root).await {
        Ok(bot) => bot,
        Err(err) => return Err(err.to_string()),
    };
    if bot.paused {
        return Err(format!("{} is paused.", bot.name));
    }
    if bot.limits.max_concurrent_runs > 0 {
        let running = match state.store.count_running_bot_runs(&bot.id).await {
            Ok(running) => running,
            Err(err) => return Err(err.to_string()),
        };
        if running >= bot.limits.max_concurrent_runs {
            return Err(format!("{} is already running {running} runs.", bot.name));
        }
    }
    if bot.limits.max_runs_per_hour > 0 {
        let since = crate::now_ms() - 3_600_000;
        let recent = match state.store.count_bot_runs_since(&bot.id, since).await {
            Ok(recent) => recent,
            Err(err) => return Err(err.to_string()),
        };
        if recent >= bot.limits.max_runs_per_hour {
            return Err(format!(
                "{} has already run {recent} times in the last hour.",
                bot.name
            ));
        }
    }

    let subject = request
        .event
        .as_ref()
        .and_then(|event| event.subject.as_deref());
    let run = match state
        .store
        .begin_bot_run(&bot.id, request.automation_id.as_deref(), subject)
        .await
    {
        Ok(run) => run,
        Err(err) => return Err(err.to_string()),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);

    let task_state = Arc::clone(state);
    let task_run = run.clone();
    tokio::spawn(async move {
        drive_run(task_state, bot, request, task_run).await;
    });
    Ok(run)
}

/// Does the run's work and records its outcome. Never returns with the run still `running`.
async fn drive_run(state: Arc<DaemonState>, bot: Bot, request: BotRunRequest, run: BotRun) {
    let mut thread_id: Option<String> = None;
    let outcome = match open_run_chat(&state, &bot, &request, &run).await {
        Ok(thread) => {
            thread_id = Some(thread.id.clone());
            run_turn(&state, &bot, &request, &thread, &run).await
        }
        Err(message) => RunOutcome::Failed(message),
    };
    let failed = matches!(outcome, RunOutcome::Failed(_));
    let (status, summary, error) = match &outcome {
        RunOutcome::Replied(text) if is_quiet_reply(text) => (BotRunStatus::Quiet, None, None),
        RunOutcome::Replied(text) => (
            BotRunStatus::Done,
            Some(first_chars(text.trim(), 300)),
            None,
        ),
        RunOutcome::Failed(message) => (BotRunStatus::Failed, None, Some(message.clone())),
    };

    match &outcome {
        // A quiet run has nothing to report, so it posts nothing even in notification mode.
        RunOutcome::Replied(_) if status == BotRunStatus::Done => {
            if request.results_to == BotResultsTo::Notification && bot.notifications.task_complete {
                notify_owner(
                    &state,
                    NewNotification {
                        source_kind: NotificationSourceKind::Bot,
                        source_id: Some(bot.id.clone()),
                        level: NotificationLevel::Success,
                        title: bot.name.clone(),
                        body: summary.clone(),
                        actions: open_thread_actions(thread_id.as_deref()),
                        sound: None,
                    },
                )
                .await;
            }
        }
        RunOutcome::Replied(_) => {}
        RunOutcome::Failed(message) => {
            if bot.notifications.could_not_finish {
                notify_owner(
                    &state,
                    NewNotification {
                        source_kind: NotificationSourceKind::Bot,
                        source_id: Some(bot.id.clone()),
                        level: NotificationLevel::Error,
                        title: format!("{} couldn't finish", bot.name),
                        body: Some(message.clone()),
                        actions: open_thread_actions(thread_id.as_deref()),
                        sound: None,
                    },
                )
                .await;
            }
        }
    }

    // Journal first, so anyone who sees the run as finished also finds its journal line.
    let now = jiff::Zoned::now();
    let date = now.strftime("%Y-%m-%d").to_string();
    let time = now.strftime("%H:%M").to_string();
    let what = match run.subject.as_deref() {
        Some(subject) => first_chars(subject, 80),
        None => first_chars(&one_line(&request.prompt), 80),
    };
    let line = format!("{time} {}: {what}", status_word(status));
    if let Err(err) =
        crate::bot_home::append_journal(std::path::Path::new(&bot.home_path), &date, &line).await
    {
        tracing::warn!(error = %err, bot_id = %bot.id, "could not append to a bot's journal");
    }

    if let Err(err) = state
        .store
        .finish_bot_run(&run.id, status, summary.as_deref(), error.as_deref())
        .await
    {
        tracing::warn!(error = %err, run_id = %run.id, "could not finish a bot run");
    }
    match state.store.record_bot_run_result(&bot.id, failed).await {
        Ok(failure) if failure.paused_now => {
            notify_owner(
                &state,
                NewNotification {
                    source_kind: NotificationSourceKind::Bot,
                    source_id: Some(bot.id.clone()),
                    level: NotificationLevel::Attention,
                    title: format!("{} was paused", bot.name),
                    body: Some(format!(
                        "It failed {} runs in a row. Open the bot to resume it.",
                        failure.consecutive_failures
                    )),
                    actions: vec![NotificationAction::OpenBot {
                        bot_id: bot.id.clone(),
                    }],
                    sound: None,
                },
            )
            .await;
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, bot_id = %bot.id, "could not record a bot run result");
        }
    }

    state.automation_hub.publish(HubEvent::BotsChanged);
}

/// The chat this run writes to: the home chat when asked for and usable, else a fresh chat. The
/// run records the chat, and a missing home chat is adopted so later runs land in it.
async fn open_run_chat(
    state: &Arc<DaemonState>,
    bot: &Bot,
    request: &BotRunRequest,
    run: &BotRun,
) -> Result<Thread, String> {
    let home = usable_home_thread(state, bot).await;
    let bot_had_home = home.is_some();
    let thread = match (request.runs_in, home) {
        (BotRunsIn::HomeChat, Some(thread)) => thread,
        _ => {
            let title = run_title(run);
            match crate::bot_rpc::open_bot_chat(state, bot, Some(title)).await {
                Ok(thread) => thread,
                Err(err) => return Err(err.message),
            }
        }
    };
    if let Err(err) = state.store.set_bot_run_thread(&run.id, &thread.id).await {
        return Err(err.to_string());
    }
    if !bot_had_home && let Err(err) = state.store.set_bot_home_thread(&bot.id, &thread.id).await {
        return Err(err.to_string());
    }
    Ok(thread)
}

/// The bot's home chat, when it still exists and was not archived.
async fn usable_home_thread(state: &Arc<DaemonState>, bot: &Bot) -> Option<Thread> {
    let Some(id) = bot.home_thread_id.as_deref() else {
        return None;
    };
    match state.store.get_thread(id).await {
        Ok(thread) if !thread.archived => Some(thread),
        _ => None,
    }
}

/// A run's new chat title: what it is about and when it started, in local time.
fn run_title(run: &BotRun) -> String {
    let what = match run.subject.as_deref() {
        Some(subject) => subject,
        None => "Run",
    };
    format!("{what} · {}", jiff::Zoned::now().strftime("%Y-%m-%d %H:%M"))
}

/// How long a run whose every model is at its usage limit may wait for the first reset.
const MAX_LIMIT_WAIT_MS: i64 = 6 * 3_600_000;
/// How long after a reset the run tries again, so the limit has really reset.
const LIMIT_RESET_GRACE_MS: i64 = 30_000;
/// How long an agent counts as limited when its limit gave no reset time.
const UNKNOWN_RESET_MS: i64 = 15 * 60_000;
/// What a backup model is told when it takes over a run.
const BACKUP_TAKEOVER_PROMPT: &str = "The previous model hit its usage limit before it finished. \
Carry on with the task from where it stopped.";

/// One model a run may use: the bot's main model or one of its backups.
struct Candidate<'a> {
    selection: &'a TaskModelSelection,
    agent_id: String,
    backup: bool,
}

/// The models a run tries, in order: the main model, then each backup. A backup that repeats an
/// earlier agent and model is left out, since it would hit the same limit.
fn model_chain(bot: &Bot) -> Vec<Candidate<'_>> {
    let mut chain: Vec<Candidate<'_>> = Vec::new();
    let all = std::iter::once((&bot.model_selection, false)).chain(
        bot.fallback
            .models
            .iter()
            .map(|selection| (selection, true)),
    );
    for (selection, backup) in all {
        let agent_id = selection.resolved_agent_id();
        if agent_id.trim().is_empty() {
            continue;
        }
        let repeat = chain.iter().any(|earlier| {
            earlier.agent_id == agent_id && earlier.selection.model == selection.model
        });
        if !repeat {
            chain.push(Candidate {
                selection,
                agent_id,
                backup,
            });
        }
    }
    chain
}

/// How one turn on one model ended.
enum Attempt {
    /// The turn finished; this is the assistant's last message, empty when it had none.
    Replied(String),
    /// The model hit its usage limit; the limit resets at this time (epoch ms) when known.
    Limited(Option<i64>),
    /// The turn could not do its work; this text says why.
    Failed(String),
}

/// The key a candidate's remembered limit is kept under: its agent and model. Some limits cover
/// one model only (a weekly limit on the largest model, say), so another model of the same
/// agent is still worth trying.
fn limit_key(candidate: &Candidate<'_>) -> String {
    match candidate.selection.model.as_deref() {
        Some(model) => format!("{}\u{0}{model}", candidate.agent_id),
        None => candidate.agent_id.clone(),
    }
}

/// When `candidate`'s remembered usage limit resets, while it has not yet.
fn known_limit(state: &DaemonState, candidate: &Candidate<'_>, now_ms: i64) -> Option<i64> {
    let key = limit_key(candidate);
    let mut limits = state.bot_agent_limits.lock();
    match limits.get(&key).copied() {
        Some(reset_at_ms) if reset_at_ms > now_ms => Some(reset_at_ms),
        Some(_) => {
            limits.remove(&key);
            None
        }
        None => None,
    }
}

/// Remembers that `candidate` is limited until `reset_at_ms`, and returns that time.
fn remember_limit(state: &DaemonState, candidate: &Candidate<'_>, reset_at_ms: Option<i64>) -> i64 {
    let until = match reset_at_ms {
        Some(reset_at_ms) => reset_at_ms,
        None => crate::now_ms().saturating_add(UNKNOWN_RESET_MS),
    };
    state
        .bot_agent_limits
        .lock()
        .insert(limit_key(candidate), until);
    until
}

/// Sends the run's prompt and waits for its turn, on the bot's main model with its reasoning
/// level. When that model is at its usage limit the run moves to the next backup, which picks up
/// the conversation; when every model is limited it waits for the first reset (if the bot allows
/// it and the reset is near) and tries once more. The thread is marked as automation-started,
/// so no turn of the run can trigger another automation.
async fn run_turn(
    state: &Arc<DaemonState>,
    bot: &Bot,
    request: &BotRunRequest,
    thread: &Thread,
    run: &BotRun,
) -> RunOutcome {
    let thread = match state.store.get_thread(&thread.id).await {
        Ok(thread) => thread,
        Err(err) => return RunOutcome::Failed(format!("The chat is unavailable: {err}")),
    };
    if matches!(
        thread.status,
        ThreadStatus::Running | ThreadStatus::WaitingApproval
    ) {
        return RunOutcome::Failed("The chat is busy.".to_string());
    }

    let chain = model_chain(bot);
    if chain.is_empty() {
        return RunOutcome::Failed("The bot has no model to run on.".to_string());
    }
    let mut prompt = build_run_prompt(&request.prompt, request.event.as_ref());
    let mut current_agent = thread.provider_agent_id.clone();
    let mut waited = false;
    loop {
        let mut earliest_reset: Option<i64> = None;
        let mut last_failure: Option<String> = None;
        for candidate in &chain {
            if let Some(reset_at_ms) = known_limit(state, candidate, crate::now_ms()) {
                earliest_reset = Some(earliest(earliest_reset, reset_at_ms));
                continue;
            }
            if candidate.agent_id != current_agent {
                // The hidden preamble is not part of the conversation a new agent is handed, so
                // the bot's instructions go with it again.
                rearm_preamble(state, bot, &thread.id).await;
            }
            if let Err(err) = state
                .store
                .set_bot_run_model(
                    &run.id,
                    &candidate.agent_id,
                    candidate.selection.model.as_deref(),
                    candidate.backup,
                )
                .await
            {
                tracing::warn!(error = %err, run_id = %run.id, "could not record a bot run's model");
            }
            state.automation_hub.publish(HubEvent::BotsChanged);
            let attempt = attempt_turn(state, bot, &thread.id, prompt.clone(), candidate).await;
            current_agent = candidate.agent_id.clone();
            match attempt {
                Attempt::Replied(text) => return RunOutcome::Replied(text),
                // The main model failing for any reason but a limit is the run's failure; a
                // backup that cannot run leaves the next backup to try.
                Attempt::Failed(message) if !candidate.backup => {
                    return RunOutcome::Failed(message);
                }
                Attempt::Failed(message) => {
                    tracing::warn!(bot_id = %bot.id, agent_id = %candidate.agent_id, error = %message, "a bot's backup model could not run");
                    last_failure = Some(message);
                }
                Attempt::Limited(reset_at_ms) => {
                    let until = remember_limit(state, candidate, reset_at_ms);
                    earliest_reset = Some(earliest(earliest_reset, until));
                    prompt = BACKUP_TAKEOVER_PROMPT.to_string();
                }
            }
        }

        let Some(reset_at_ms) = earliest_reset else {
            return RunOutcome::Failed(match last_failure {
                Some(message) => message,
                None => "The bot's models could not run.".to_string(),
            });
        };
        let wait_ms = reset_at_ms
            .saturating_add(LIMIT_RESET_GRACE_MS)
            .saturating_sub(crate::now_ms())
            .max(0);
        if waited || !bot.fallback.wait_for_reset || wait_ms > MAX_LIMIT_WAIT_MS {
            return RunOutcome::Failed(limited_message(chain.len(), reset_at_ms));
        }
        // The run resumes the chat itself, so the daemon's own resume of limited chats stays out.
        opt_out_of_auto_resume(state, &thread.id).await;
        let wait = match u64::try_from(wait_ms) {
            Ok(wait_ms) => Duration::from_millis(wait_ms),
            Err(_) => Duration::ZERO,
        };
        tokio::time::sleep(wait).await;
        waited = true;
        prompt = crate::usage_limit_resume::USAGE_LIMIT_CONTINUATION_PROMPT.to_string();
    }
}

/// Starts one turn on `candidate` and waits for it to end.
async fn attempt_turn(
    state: &Arc<DaemonState>,
    bot: &Bot,
    thread_id: &str,
    prompt: String,
    candidate: &Candidate<'_>,
) -> Attempt {
    // Subscribe before the turn starts, so its end cannot be missed.
    let ends = crate::turn_wait::subscribe(&state.store);
    // Mark the thread first: the turn's id is only known once the send returns, and a turn that
    // ends before then must still not trigger automations.
    state.automation_hub.begin_starting(thread_id);
    let sent = state
        .agent_manager
        .send_turn_on_agent(
            thread_id,
            prompt,
            Vec::new(),
            candidate.selection.model.clone(),
            candidate.selection.config_values(),
            None,
            None,
            None,
            Some(candidate.agent_id.clone()),
        )
        .await;
    let turn_id = match sent {
        Ok(turn) => {
            state.automation_hub.note_caused_turn(&turn.id);
            turn.id
        }
        Err(err) => {
            state.automation_hub.finish_starting(thread_id);
            return Attempt::Failed(err.to_string());
        }
    };
    state.automation_hub.finish_starting(thread_id);

    let seconds = bot.limits.max_runtime_seconds.clamp(60, 21_600);
    let timeout = match u64::try_from(seconds) {
        Ok(seconds) => Duration::from_secs(seconds),
        Err(_) => Duration::from_secs(21_600),
    };
    let end = crate::turn_wait::wait_for_turn_end(&state.store, ends, &turn_id, timeout).await;
    if end == crate::turn_wait::TurnEnd::Failed
        && let Some(reset_at_ms) = usage_limit_of(state, thread_id, &turn_id).await
    {
        return Attempt::Limited(reset_at_ms);
    }
    if !end.succeeded() {
        return Attempt::Failed(end.describe().to_string());
    }
    match state.store.latest_assistant_message_text(thread_id).await {
        Ok(Some(text)) => Attempt::Replied(text),
        Ok(None) => Attempt::Replied(String::new()),
        Err(err) => Attempt::Failed(format!("The reply could not be read: {err}")),
    }
}

/// `Some(reset time)` when `turn_id` ended on a usage limit; the inner value is `None` when the
/// agent gave no reset time.
async fn usage_limit_of(
    state: &Arc<DaemonState>,
    thread_id: &str,
    turn_id: &str,
) -> Option<Option<i64>> {
    match state.store.get_thread(thread_id).await {
        Ok(thread) => match thread.usage_limit.as_deref() {
            Some(limit) if limit.turn_id == turn_id => Some(limit.reset_at_ms),
            _ => None,
        },
        Err(_) => None,
    }
}

/// Primes the chat's next turn with the bot's preamble again, logging when it cannot.
async fn rearm_preamble(state: &Arc<DaemonState>, bot: &Bot, thread_id: &str) {
    let home = std::path::Path::new(&bot.home_path);
    let preamble = match crate::bot_rpc::bot_preamble_text(bot, home).await {
        Ok(preamble) => preamble,
        Err(err) => {
            tracing::warn!(error = %err, bot_id = %bot.id, "could not read a bot's preamble");
            return;
        }
    };
    if let Err(err) = state
        .store
        .set_thread_pending_preamble(thread_id, Some(&preamble))
        .await
    {
        tracing::warn!(error = %err, bot_id = %bot.id, "could not prime a bot chat's preamble");
    }
}

/// Tells the daemon's resume of limited chats to leave this chat's current limit alone.
async fn opt_out_of_auto_resume(state: &Arc<DaemonState>, thread_id: &str) {
    let thread = match state.store.get_thread(thread_id).await {
        Ok(thread) => thread,
        Err(_) => return,
    };
    let Some(limit) = thread.usage_limit.as_deref() else {
        return;
    };
    let Some(reset_at_ms) = limit.reset_at_ms else {
        return;
    };
    if let Err(err) = state
        .store
        .set_limit_recovery(thread_id, &limit.turn_id, reset_at_ms, Some(false), None)
        .await
    {
        tracing::warn!(error = %err, thread_id = %thread_id, "could not opt a bot chat out of auto-resume");
    }
}

/// The earlier of a known time and another one.
fn earliest(current: Option<i64>, candidate: i64) -> i64 {
    match current {
        Some(current) => current.min(candidate),
        None => candidate,
    }
}

/// Why a run stopped with every model at its limit, with when the first one resets.
fn limited_message(model_count: usize, reset_at_ms: i64) -> String {
    let when = match jiff::Timestamp::from_millisecond(reset_at_ms) {
        Ok(timestamp) => timestamp
            .to_zoned(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => "later".to_string(),
    };
    if model_count > 1 {
        format!("Every model this bot can use is at its usage limit. The first resets at {when}.")
    } else {
        format!(
            "The bot's model is at its usage limit until {when}. Add a backup model to keep it working."
        )
    }
}

/// Adds one notification, logging rather than failing the run when the inbox write fails.
async fn notify_owner(state: &Arc<DaemonState>, input: NewNotification) {
    if let Err(err) = crate::notifications::notify(state, input).await {
        tracing::warn!(error = %err, "failed to post a bot notification");
    }
}

/// The actions for a notification about a run: open its chat, when the run got one.
fn open_thread_actions(thread_id: Option<&str>) -> Vec<NotificationAction> {
    match thread_id {
        Some(thread_id) => vec![NotificationAction::OpenThread {
            thread_id: thread_id.to_string(),
        }],
        None => Vec::new(),
    }
}

/// The journal word for a run's status.
fn status_word(status: BotRunStatus) -> &'static str {
    match status {
        BotRunStatus::Queued => "queued",
        BotRunStatus::Running => "running",
        BotRunStatus::Done => "done",
        BotRunStatus::Quiet => "quiet",
        BotRunStatus::Failed => "failed",
        BotRunStatus::Cancelled => "cancelled",
    }
}

/// `text` cut to at most `max_chars` characters, never splitting one.
fn first_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

/// `text` on one line, so a multi-line prompt cannot break a journal entry.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(agent_id: &str, model: Option<&str>) -> TaskModelSelection {
        TaskModelSelection {
            agent_id: agent_id.to_string(),
            instance_id: None,
            model: model.map(str::to_string),
            options: None,
        }
    }

    fn chain_of(bot: &Bot) -> Vec<(String, Option<String>, bool)> {
        model_chain(bot)
            .iter()
            .map(|candidate| {
                (
                    candidate.agent_id.clone(),
                    candidate.selection.model.clone(),
                    candidate.backup,
                )
            })
            .collect()
    }

    #[test]
    fn the_chain_is_the_main_model_then_each_backup() {
        let mut bot = crate::bot_preamble::tests::sample_bot();
        bot.fallback.models = vec![
            selection("codex", Some("gpt-5")),
            selection("opencode", None),
        ];
        assert_eq!(
            chain_of(&bot),
            vec![
                ("claude".to_string(), None, false),
                ("codex".to_string(), Some("gpt-5".to_string()), true),
                ("opencode".to_string(), None, true),
            ]
        );
    }

    #[test]
    fn a_backup_that_repeats_a_model_or_names_no_agent_is_skipped() {
        let mut bot = crate::bot_preamble::tests::sample_bot();
        bot.fallback.models = vec![
            selection("claude", None),
            selection("", Some("x")),
            selection("claude", Some("claude-haiku")),
        ];
        assert_eq!(
            chain_of(&bot),
            vec![
                ("claude".to_string(), None, false),
                ("claude".to_string(), Some("claude-haiku".to_string()), true),
            ]
        );
    }

    #[test]
    fn the_limit_message_suggests_a_backup_only_without_one() {
        assert!(limited_message(1, 0).contains("Add a backup model"));
        assert!(limited_message(2, 0).starts_with("Every model"));
    }
}
