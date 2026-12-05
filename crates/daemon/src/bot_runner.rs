//! Runs a bot once: pick a chat, send the run's prompt as an unattended turn, wait for it, then
//! record how it ended and tell the owner when the bot's notification policy asks for it.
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
    NotificationSourceKind, Thread, ThreadStatus,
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
            run_turn(&state, &bot, &request, &thread).await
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
                    },
                )
                .await;
            }
        }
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
                },
            )
            .await;
        }
        Ok(_) => {}
        Err(err) => {
            tracing::warn!(error = %err, bot_id = %bot.id, "could not record a bot run result");
        }
    }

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

/// Sends the run's prompt and waits for its turn. The thread is marked as automation-started, so
/// the turn can never trigger another automation.
async fn run_turn(
    state: &Arc<DaemonState>,
    bot: &Bot,
    request: &BotRunRequest,
    thread: &Thread,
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

    // Subscribe before the turn starts, so its end cannot be missed.
    let ends = crate::turn_wait::subscribe(&state.store);
    let prompt = build_run_prompt(&request.prompt, request.event.as_ref());
    // Mark the thread first: the turn's id is only known once `send_turn` returns, and a turn
    // that ends before then must still not trigger automations.
    state.automation_hub.begin_starting(&thread.id);
    let sent = state
        .agent_manager
        .send_turn(
            &thread.id,
            prompt,
            Vec::new(),
            None,
            Vec::new(),
            None,
            None,
            None,
        )
        .await;
    let turn_id = match sent {
        Ok(turn) => {
            state.automation_hub.note_caused_turn(&turn.id);
            turn.id
        }
        Err(err) => {
            state.automation_hub.finish_starting(&thread.id);
            return RunOutcome::Failed(err.to_string());
        }
    };
    state.automation_hub.finish_starting(&thread.id);

    let seconds = bot.limits.max_runtime_seconds.clamp(60, 21_600);
    let timeout = match u64::try_from(seconds) {
        Ok(seconds) => Duration::from_secs(seconds),
        Err(_) => Duration::from_secs(21_600),
    };
    let end = crate::turn_wait::wait_for_turn_end(&state.store, ends, &turn_id, timeout).await;
    if !end.succeeded() {
        return RunOutcome::Failed(end.describe().to_string());
    }
    match state.store.latest_assistant_message_text(&thread.id).await {
        Ok(Some(text)) => RunOutcome::Replied(text),
        Ok(None) => RunOutcome::Replied(String::new()),
        Err(err) => RunOutcome::Failed(format!("The reply could not be read: {err}")),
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
