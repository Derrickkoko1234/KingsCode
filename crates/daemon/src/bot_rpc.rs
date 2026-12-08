//! The `bots.*` RPCs: creating, editing and deleting bots, their home files, and their chats.
//!
//! A bot is a store row plus a home folder, so every mutation here keeps those two in step:
//! creating a bot makes its folder and its first chat, and deleting one archives its chats before
//! retiring the folder. Clients subscribe on topic `bots` and re-read the list on `BotsChanged`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kingscode_core::{AutomationRecord, BotItemPatch, BotPatch, NewBot};
use kingscode_protocol::{
    AutomationAction, AutomationRunNowInput, AutomationUpsertInput, Bot, BotChatsListInput,
    BotChatsListResult, BotChatsNewInput, BotChatsNewResult, BotCreateInput, BotDeleteInput,
    BotDeleteResult, BotEventTrigger, BotEventTriggerDeleteInput, BotEventTriggerDeleteResult,
    BotEventTriggerMutationResult, BotEventTriggerRunNowInput, BotEventTriggerUpsertInput,
    BotEventTriggersListInput, BotEventTriggersListResult, BotFallback, BotHomeFile,
    BotItemAnswerInput, BotItemCommentInput, BotItemMutationResult, BotItemSetStatusInput,
    BotItemShowInput, BotItemShowResult, BotItemStatus, BotItemsListInput, BotItemsListResult,
    BotListResult, BotMutationResult, BotReadHomeInput, BotReadHomeResult, BotResultsTo,
    BotRunNowInput, BotRunNowResult, BotRunsIn, BotRunsListInput, BotRunsListResult, BotSchedule,
    BotScheduleDeleteInput, BotScheduleDeleteResult, BotScheduleMutationResult,
    BotScheduleRunNowInput, BotScheduleUpsertInput, BotSchedulesListInput, BotSchedulesListResult,
    BotSetPausedInput, BotSkill, BotSkillDeleteInput, BotSkillDeleteResult, BotSkillWriteInput,
    BotSkillWriteResult, BotSkillsListInput, BotSkillsListResult, BotTemplatesResult,
    BotUpdateInput, BotWriteHomeInput, BotWriteHomeResult, InteractionMode, RpcError, RuntimeMode,
    ScheduledTaskUpsertInput, TaskModelSelection, TaskThreadMode, Thread, ThreadCreateParams,
    WorkspaceMode,
};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;

use crate::DaemonState;
use crate::automation_hub::HubEvent;
use crate::ws::{WsOutbound, map_core_error};

/// The topic a subscribed client receives bot-list snapshots on.
pub const TOPIC_BOTS: &str = "bots";

/// How many runs `bots.runs.list` returns when the caller names no limit.
const DEFAULT_RUNS_LIMIT: i64 = 50;

/// How much text an item comment or answer may carry.
const MAX_ITEM_BODY_CHARS: usize = 4_000;

/// The prompt for `bots.runNow` when the caller does not write one.
const DEFAULT_RUN_NOW_PROMPT: &str = "This is a manual run. Do what your SOUL.md says you do when \
                                       you wake up, then report briefly.";

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|err| RpcError {
        code: "invalid_params".to_string(),
        message: format!("Invalid RPC params: {err}"),
    })
}

fn serialize<T: Serialize>(value: T) -> Result<Value, RpcError> {
    serde_json::to_value(value).map_err(|err| RpcError {
        code: "internal_error".to_string(),
        message: format!("Failed to serialize RPC result: {err}"),
    })
}

fn internal_error(message: String) -> RpcError {
    RpcError {
        code: "internal_error".to_string(),
        message,
    }
}

/// The most backup models a bot may keep.
const MAX_BACKUP_MODELS: usize = 3;

/// Checks a bot's backup models: each names an agent, and there are at most
/// [`MAX_BACKUP_MODELS`].
fn validate_fallback(fallback: BotFallback) -> Result<BotFallback, RpcError> {
    if fallback.models.len() > MAX_BACKUP_MODELS {
        return Err(invalid_params(format!(
            "A bot can keep at most {MAX_BACKUP_MODELS} backup models."
        )));
    }
    if fallback
        .models
        .iter()
        .any(|model| model.resolved_agent_id().trim().is_empty())
    {
        return Err(invalid_params("Each backup model needs an agent."));
    }
    Ok(fallback)
}

fn invalid_params(message: impl Into<String>) -> RpcError {
    RpcError {
        code: "invalid_params".to_string(),
        message: message.into(),
    }
}

/// The folder bot homes live in under the data directory.
fn home_root(state: &Arc<DaemonState>) -> PathBuf {
    crate::bot_home::bots_root(state.store.data_dir())
}

/// Whether `method` is one of this module's.
pub fn handles(method: &str) -> bool {
    method.starts_with("bots.")
}

/// Reads a bot, or the RPC error its missing row maps to.
async fn get_bot(state: &Arc<DaemonState>, id: &str) -> Result<Bot, RpcError> {
    match state.store.get_bot(id, &home_root(state)).await {
        Ok(bot) => Ok(bot),
        Err(err) => Err(map_core_error(err)),
    }
}

/// Deletes a bot row that could not be finished, so no half-made bot is left behind.
///
/// The original error is the one the caller returns; a failed cleanup is only logged.
async fn delete_half_made_bot(state: &Arc<DaemonState>, id: &str) {
    if let Err(err) = state.store.delete_bot(id).await {
        tracing::warn!(error = %err, bot_id = %id, "failed to delete a half-made bot");
    }
}

/// Creates a bot's first chat: a thread in the scratch project whose working directory is the
/// bot's home, tagged with the bot id and primed with the hidden preamble.
pub(crate) async fn open_bot_chat(
    state: &Arc<DaemonState>,
    bot: &Bot,
    title: Option<String>,
) -> Result<Thread, RpcError> {
    let scratch_root = crate::scratch::scratch_root(state.store.data_dir());
    let project = match state.store.ensure_scratch_project(&scratch_root).await {
        Ok(project) => project,
        Err(err) => return Err(map_core_error(err)),
    };
    // `ensure_bot_home` never overwrites the user's edited SOUL.md, so re-running it is safe.
    let home = match crate::bot_home::ensure_bot_home(
        state.store.data_dir(),
        &bot.slug,
        &bot.name,
        &bot.purpose,
    )
    .await
    {
        Ok(home) => home,
        Err(err) => return Err(internal_error(err)),
    };
    let title = match title {
        Some(title) => title,
        None => bot.name.clone(),
    };
    let params = ThreadCreateParams {
        id: None,
        project_id: project.id,
        title: Some(title),
        provider: None,
        provider_agent_id: Some(bot.model_selection.resolved_agent_id()),
        model: bot.model_selection.model.clone(),
        workspace_mode: Some(WorkspaceMode::Local),
        runtime_mode: Some(bot.runtime_mode),
        interaction_mode: None,
        branch: None,
        base_ref: None,
        worktree_path: Some(home.to_string_lossy().into_owned()),
        start_from_origin: None,
        initial_message: None,
        worktree_submodules: None,
    };
    let thread = match crate::ws::create_thread_internal(state, params, None).await {
        Ok(thread) => thread,
        Err(err) => return Err(err),
    };
    let preamble = match bot_preamble_text(bot, &home).await {
        Ok(preamble) => preamble,
        Err(err) => return Err(internal_error(err)),
    };
    match state
        .store
        .assign_thread_to_bot(&thread.id, &bot.id, Some(&preamble))
        .await
    {
        Ok(thread) => Ok(thread),
        Err(err) => Err(map_core_error(err)),
    }
}

/// The hidden preamble a bot chat's next turn starts with: who the bot is, from its SOUL.md and
/// MEMORY.md in `home`.
pub(crate) async fn bot_preamble_text(bot: &Bot, home: &Path) -> Result<String, String> {
    let soul = match crate::bot_home::read_home_file(home, BotHomeFile::Soul).await {
        Ok(soul) => soul,
        Err(err) => return Err(err),
    };
    let memory = match crate::bot_home::read_home_file(home, BotHomeFile::Memory).await {
        Ok(memory) => memory,
        Err(err) => return Err(err),
    };
    Ok(crate::bot_preamble::build_preamble(bot, &soul, &memory))
}

/// Every bot, in sidebar order.
async fn bots_snapshot(state: &Arc<DaemonState>) -> Result<BotListResult, RpcError> {
    let bots = match state.store.list_bots(&home_root(state)).await {
        Ok(bots) => bots,
        Err(err) => return Err(map_core_error(err)),
    };
    Ok(BotListResult { bots })
}

/// `bots.templates`: the starter bots the gallery offers, in catalog order.
fn list_templates() -> Result<Value, RpcError> {
    let templates = crate::bot_templates::templates()
        .into_iter()
        .map(|template| template.template)
        .collect();
    serialize(BotTemplatesResult { templates })
}

/// Creates the schedules and event triggers a template ships with, all off. The owner turns on
/// the ones they want in the bot's Triggers tab, so a new bot never wakes up unasked.
async fn create_template_triggers(
    state: &Arc<DaemonState>,
    bot: &Bot,
    template: &crate::bot_templates::Template,
    enabled: &[String],
) -> Result<(), RpcError> {
    let starts_on = |name: &str| enabled.iter().any(|wanted| wanted == name);
    for entry in &template.template.schedules {
        let input = BotScheduleUpsertInput {
            bot_id: bot.id.clone(),
            id: None,
            title: entry.title.clone(),
            prompt: entry.prompt.clone(),
            enabled: starts_on(&entry.title),
            schedule: entry.schedule.clone(),
            runs_in: Some(entry.runs_in),
            results_to: Some(entry.results_to),
        };
        if let Err(err) = save_bot_schedule(state, input).await {
            return Err(err);
        }
    }
    for entry in &template.template.event_triggers {
        let input = BotEventTriggerUpsertInput {
            bot_id: bot.id.clone(),
            id: None,
            name: entry.name.clone(),
            enabled: starts_on(&entry.name),
            trigger: entry.trigger.clone(),
            conditions: Vec::new(),
            prompt: entry.prompt.clone(),
            runs_in: Some(entry.runs_in),
            results_to: Some(entry.results_to),
        };
        let params = match serialize(input) {
            Ok(params) => params,
            Err(err) => return Err(err),
        };
        if let Err(err) = upsert_event_trigger(state, params).await {
            return Err(err);
        }
    }
    Ok(())
}

/// `bots.create`: stores the row, makes the home folder, and opens the bot's first chat. A
/// template also seeds SOUL.md and its skills, and adds its triggers: the ones the owner picked
/// start on, the rest off.
async fn create_bot(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotCreateInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let template = match input.template_id.as_deref() {
        Some(id) => match crate::bot_templates::find_template(id) {
            Some(template) => Some(template),
            None => return Err(invalid_params(format!("Unknown bot template '{id}'."))),
        },
        None => None,
    };
    let root = home_root(state);
    let model_selection = match input.model_selection {
        Some(model_selection) => model_selection,
        None => {
            let settings = match state.store.get_settings().await {
                Ok(settings) => settings,
                Err(err) => return Err(map_core_error(err)),
            };
            TaskModelSelection {
                agent_id: settings.default_agent_id,
                instance_id: None,
                model: None,
                options: None,
            }
        }
    };
    let fallback = match input.fallback {
        Some(fallback) => match validate_fallback(fallback) {
            Ok(fallback) => fallback,
            Err(err) => return Err(err),
        },
        None => BotFallback::default(),
    };
    let runtime_mode = match input.runtime_mode {
        Some(runtime_mode) => runtime_mode,
        None => RuntimeMode::default(),
    };
    let purpose = match input.purpose {
        Some(purpose) => purpose,
        None => match &template {
            Some(template) => template.template.summary.clone(),
            None => String::new(),
        },
    };
    let avatar = match input.avatar {
        Some(avatar) => Some(avatar),
        None => template
            .as_ref()
            .map(|template| template.template.avatar.clone()),
    };
    let project_ids = match input.project_ids {
        Some(project_ids) => project_ids,
        None => Vec::new(),
    };
    let new_bot = NewBot {
        name: input.name,
        purpose,
        avatar,
        template_id: input.template_id,
        project_ids,
        model_selection,
        fallback,
        runtime_mode,
        home_root: root.clone(),
    };
    let bot = match state.store.create_bot(new_bot).await {
        Ok(bot) => bot,
        Err(err) => return Err(map_core_error(err)),
    };
    let home = match crate::bot_home::ensure_bot_home(
        state.store.data_dir(),
        &bot.slug,
        &bot.name,
        &bot.purpose,
    )
    .await
    {
        Ok(home) => home,
        Err(message) => {
            delete_half_made_bot(state, &bot.id).await;
            return Err(internal_error(message));
        }
    };
    if let Some(template) = &template {
        let soul = template.soul.replace("{Name}", &bot.name);
        if let Err(err) = crate::bot_home::write_home_file(&home, BotHomeFile::Soul, &soul).await {
            delete_half_made_bot(state, &bot.id).await;
            return Err(internal_error(err));
        }
        for (file_name, body) in &template.skills {
            if let Err(err) = crate::bot_home::write_skill(&home, file_name, body).await {
                delete_half_made_bot(state, &bot.id).await;
                return Err(internal_error(err));
            }
        }
    }
    if let Some(custom_soul) = input.soul.as_deref()
        && !custom_soul.trim().is_empty()
        && let Err(err) =
            crate::bot_home::write_home_file(&home, BotHomeFile::Soul, custom_soul).await
    {
        delete_half_made_bot(state, &bot.id).await;
        return Err(invalid_params(err));
    }
    let thread = match open_bot_chat(state, &bot, None).await {
        Ok(thread) => thread,
        Err(err) => {
            delete_half_made_bot(state, &bot.id).await;
            return Err(err);
        }
    };
    if let Err(err) = state.store.set_bot_home_thread(&bot.id, &thread.id).await {
        delete_half_made_bot(state, &bot.id).await;
        return Err(map_core_error(err));
    }
    let enabled_triggers = match input.enabled_template_triggers {
        Some(names) => names,
        None => Vec::new(),
    };
    if let Some(template) = &template
        && let Err(err) = create_template_triggers(state, &bot, template, &enabled_triggers).await
    {
        delete_half_made_bot(state, &bot.id).await;
        return Err(err);
    }
    // Re-read so the result carries the home thread id the store just wrote.
    let bot = match state.store.get_bot(&bot.id, &root).await {
        Ok(bot) => bot,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotMutationResult { bot })
}

/// `bots.update`: applies the given fields and keeps the slug.
async fn update_bot(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotUpdateInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let fallback = match input.fallback {
        Some(fallback) => match validate_fallback(fallback) {
            Ok(fallback) => Some(fallback),
            Err(err) => return Err(err),
        },
        None => None,
    };
    let patch = BotPatch {
        name: input.name,
        purpose: input.purpose,
        // The UI only sends an avatar to set one, so a sent value always replaces it.
        avatar: input.avatar.map(Some),
        project_ids: input.project_ids,
        model_selection: input.model_selection,
        fallback,
        runtime_mode: input.runtime_mode,
        tools: input.tools,
        notifications: input.notifications,
        limits: input.limits,
        sidebar_order: input.sidebar_order.map(Some),
    };
    let bot = match state
        .store
        .update_bot(&input.id, patch, &home_root(state))
        .await
    {
        Ok(bot) => bot,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotMutationResult { bot })
}

/// `bots.setPaused`: pauses or resumes a bot.
async fn set_paused(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotSetPausedInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match state
        .store
        .set_bot_paused(&input.id, input.paused, &home_root(state))
        .await
    {
        Ok(bot) => bot,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotMutationResult { bot })
}

/// `bots.delete`: archives the bot's chats, deletes the row, then retires the home folder.
async fn delete_bot(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotDeleteInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let threads = match state.store.list_bot_threads(&bot.id).await {
        Ok(threads) => threads,
        Err(err) => return Err(map_core_error(err)),
    };
    for thread in &threads {
        // Archived chats leave the sidebar, so they never reappear as unowned "No project" chats.
        if let Err(err) = state.store.archive_thread(&thread.id, true).await {
            return Err(map_core_error(err));
        }
    }
    if let Err(err) = state.store.delete_bot(&bot.id).await {
        return Err(map_core_error(err));
    }
    if let Err(err) = crate::bot_home::retire_bot_home(state.store.data_dir(), &bot.slug).await {
        // The bot is already gone; a folder the user can recover is better than a failed delete.
        tracing::warn!(error = %err, bot_id = %bot.id, "failed to retire a deleted bot home");
    }
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotDeleteResult { id: input.id })
}

/// `bots.readHome`: reads SOUL.md or MEMORY.md.
async fn read_home(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotReadHomeInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let content = match crate::bot_home::read_home_file(Path::new(&bot.home_path), input.file).await
    {
        Ok(content) => content,
        Err(err) => return Err(internal_error(err)),
    };
    serialize(BotReadHomeResult {
        file: input.file,
        content,
    })
}

/// `bots.writeHome`: replaces SOUL.md or MEMORY.md, and clears the first-run flag once the user
/// has written their own SOUL.md.
async fn write_home(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotWriteHomeInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    if let Err(err) =
        crate::bot_home::write_home_file(Path::new(&bot.home_path), input.file, &input.content)
            .await
    {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: err,
        });
    }
    let wrote_soul = input.file == BotHomeFile::Soul && !input.content.is_empty();
    if wrote_soul
        && bot.first_run
        && let Err(err) = state.store.set_bot_first_run(&bot.id, false).await
    {
        return Err(map_core_error(err));
    }
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotWriteHomeResult { file: input.file })
}

/// `bots.skills.list`: every markdown playbook in the bot's `skills/` folder.
async fn list_skills(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotSkillsListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let rows = match crate::bot_home::list_skills(Path::new(&bot.home_path)).await {
        Ok(rows) => rows,
        Err(err) => return Err(internal_error(err)),
    };
    let skills = rows
        .into_iter()
        .map(|(name, content)| BotSkill { name, content })
        .collect();
    serialize(BotSkillsListResult { skills })
}

/// `bots.skills.write`: creates or replaces a markdown playbook in `skills/`.
async fn write_skill(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotSkillWriteInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    if let Err(err) =
        crate::bot_home::write_skill(Path::new(&bot.home_path), &input.name, &input.content).await
    {
        return Err(invalid_params(err));
    }
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotSkillWriteResult {
        skill: BotSkill {
            name: input.name,
            content: input.content,
        },
    })
}

/// `bots.skills.delete`: removes a markdown playbook from `skills/`.
async fn delete_skill(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotSkillDeleteInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    if let Err(err) = crate::bot_home::delete_skill(Path::new(&bot.home_path), &input.name).await {
        return Err(invalid_params(err));
    }
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotSkillDeleteResult { name: input.name })
}

/// `bots.chats.list`: the bot's home thread and its chats.
async fn list_chats(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotChatsListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let threads = match state.store.list_bot_threads(&bot.id).await {
        Ok(threads) => threads,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotChatsListResult {
        home_thread_id: bot.home_thread_id,
        threads,
    })
}

/// `bots.chats.new`: opens one more chat for the bot.
async fn new_chat(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotChatsNewInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let thread = match open_bot_chat(state, &bot, input.title).await {
        Ok(thread) => thread,
        Err(err) => return Err(err),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotChatsNewResult { thread })
}

/// `bots.runs.list`: the bot's runs, newest first.
async fn list_runs(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotRunsListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let limit = match input.limit {
        Some(limit) => limit,
        None => DEFAULT_RUNS_LIMIT,
    };
    let runs = match state.store.list_bot_runs(&input.id, limit).await {
        Ok(runs) => runs,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotRunsListResult { runs })
}

/// `bots.items.list`: the bot's items, open ones first.
async fn list_items(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotItemsListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let include_closed = match input.include_closed {
        Some(include_closed) => include_closed,
        None => false,
    };
    let items = match state.store.list_bot_items(&input.id, include_closed).await {
        Ok(items) => items,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotItemsListResult { items })
}

/// `bots.items.show`: one item and its history.
async fn show_item(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotItemShowInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let item = match state.store.get_bot_item(&input.id).await {
        Ok(item) => item,
        Err(err) => return Err(map_core_error(err)),
    };
    let events = match state.store.list_bot_item_events(&item.id).await {
        Ok(events) => events,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotItemShowResult { item, events })
}

/// `bots.items.setStatus`: the owner moves an item, as the bot can with its own tools.
async fn set_item_status(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotItemSetStatusInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let patch = BotItemPatch {
        status: Some(input.status),
        ..BotItemPatch::default()
    };
    let item = match state
        .store
        .update_bot_item(&input.id, patch, None, "user")
        .await
    {
        Ok(item) => item,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotItemMutationResult { item })
}

/// Reads a comment or answer body: trimmed, non-empty and length-limited.
fn item_body(text: String, what: &str) -> Result<String, RpcError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(invalid_params(format!("An item {what} cannot be empty.")));
    }
    if trimmed.chars().count() > MAX_ITEM_BODY_CHARS {
        return Err(invalid_params(format!(
            "An item {what} is at most {MAX_ITEM_BODY_CHARS} characters."
        )));
    }
    Ok(trimmed.to_string())
}

/// `bots.items.comment`: adds the owner's note to an item's history.
async fn comment_item(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotItemCommentInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let body = match item_body(input.body, "comment") {
        Ok(body) => body,
        Err(err) => return Err(err),
    };
    if let Err(err) = state
        .store
        .add_bot_item_event(&input.id, "user", "comment", Some(&body))
        .await
    {
        return Err(map_core_error(err));
    }
    let item = match state.store.get_bot_item(&input.id).await {
        Ok(item) => item,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotItemMutationResult { item })
}

/// `bots.items.answer`: records the owner's answer, clears the question and wakes the bot so it
/// can continue. A run the bot's limits refuse still leaves the answer saved.
async fn answer_item(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotItemAnswerInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let answer = match item_body(input.answer, "answer") {
        Ok(answer) => answer,
        Err(err) => return Err(err),
    };
    let item = match state.store.get_bot_item(&input.id).await {
        Ok(item) => item,
        Err(err) => return Err(map_core_error(err)),
    };
    if item.status != BotItemStatus::NeedsYou {
        return Err(invalid_params("That item is not waiting on an answer."));
    }
    let ask = match &item.question {
        Some(question) => question.ask.clone(),
        // The store keeps the two together, so a `needs_you` item always has its question.
        None => {
            return Err(internal_error(format!(
                "item '{}' is needs_you without a question",
                item.id
            )));
        }
    };
    if let Err(err) = state
        .store
        .add_bot_item_event(&item.id, "user", "answer", Some(&answer))
        .await
    {
        return Err(map_core_error(err));
    }
    let patch = BotItemPatch {
        status: Some(BotItemStatus::Working),
        ..BotItemPatch::default()
    };
    let item = match state
        .store
        .update_bot_item(&item.id, patch, None, "user")
        .await
    {
        Ok(item) => item,
        Err(err) => return Err(map_core_error(err)),
    };
    state.automation_hub.publish(HubEvent::BotsChanged);

    // The owner's answer is their own words, so it rides in the prompt unfenced.
    let prompt = format!(
        "The owner answered item #{} ({}).\nQuestion: {}\nAnswer: {}\nContinue that work.",
        item.number, item.title, ask, answer
    );
    let request = crate::bot_runner::BotRunRequest {
        bot_id: item.bot_id.clone(),
        prompt,
        runs_in: BotRunsIn::HomeChat,
        results_to: BotResultsTo::Chat,
        automation_id: None,
        event: Some(crate::bot_preamble::BotEvent {
            source: "user".to_string(),
            kind: "item_answered".to_string(),
            subject: Some(format!("item:{}", item.id)),
            facts: Vec::new(),
            untrusted: None,
        }),
    };
    if let Err(message) = crate::bot_runner::start_bot_run(state, request).await {
        // The answer is saved either way; a paused bot or a reached limit only stops the wake-up.
        tracing::warn!(error = %message, item_id = %item.id, "could not wake a bot for an answered item");
    }
    serialize(BotItemMutationResult { item })
}

/// One saved task as the bot's schedule shape.
fn schedule_from_record(record: kingscode_core::ScheduledTaskRecord) -> BotSchedule {
    let runs_in = record.bot_runs_in;
    let results_to = record.bot_results_to;
    BotSchedule {
        task: record.task,
        runs_in,
        results_to,
    }
}

/// `bots.schedules.list`: the bot's own time, reminder and webhook triggers.
async fn list_schedules(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotSchedulesListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let records = match state.store.list_bot_scheduled_tasks(&bot.id).await {
        Ok(records) => records,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotSchedulesListResult {
        schedules: records.into_iter().map(schedule_from_record).collect(),
    })
}

/// Saves a scheduled task in the bot's scratch project and binds it to the bot, so firing it
/// wakes the bot instead of prompting a thread.
///
/// Shared by `bots.schedules.upsert` and the bot's own `bot_schedule_create` tool.
pub(crate) async fn save_bot_schedule(
    state: &Arc<DaemonState>,
    input: BotScheduleUpsertInput,
) -> Result<BotSchedule, RpcError> {
    let bot = match get_bot(state, &input.bot_id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    // An edit may only change one of this bot's own schedules.
    if let Some(id) = input.id.as_deref() {
        let existing = match state.store.get_scheduled_task(id).await {
            Ok(record) => record,
            Err(err) => return Err(map_core_error(err)),
        };
        match existing.bot_id.as_deref() {
            Some(owner) if owner == bot.id.as_str() => {}
            _ => {
                return Err(RpcError {
                    code: "invalid_params".to_string(),
                    message: "That schedule does not belong to this bot.".to_string(),
                });
            }
        }
    }
    let runs_in = match input.runs_in {
        Some(runs_in) => runs_in,
        None => BotRunsIn::default(),
    };
    let results_to = match input.results_to {
        Some(results_to) => results_to,
        None => BotResultsTo::default(),
    };
    let scratch_root = crate::scratch::scratch_root(state.store.data_dir());
    let project = match state.store.ensure_scratch_project(&scratch_root).await {
        Ok(project) => project,
        Err(err) => return Err(map_core_error(err)),
    };
    let upsert = ScheduledTaskUpsertInput {
        id: input.id.clone(),
        require_existing: input.id.as_ref().map(|_| true),
        title: input.title,
        prompt: input.prompt,
        enabled: input.enabled,
        schedule: input.schedule,
        project_id: project.id,
        thread_id: None,
        unbind_thread: None,
        thread_mode: Some(TaskThreadMode::NewThread),
        workspace_strategy: None,
        model_selection: bot.model_selection.clone(),
        runtime_mode: bot.runtime_mode,
        interaction_mode: InteractionMode::Default,
        created_by: Some("user".to_string()),
        creation_source: Some("bot".to_string()),
    };
    let task = match crate::automation_rpc::save_scheduled_task(state, upsert).await {
        Ok(task) => task,
        Err(err) => return Err(err),
    };
    if let Err(err) = state
        .store
        .set_scheduled_task_bot(&task.id, &bot.id, runs_in, results_to)
        .await
    {
        return Err(map_core_error(err));
    }
    // The save's result is re-read so it carries the bot binding just written.
    let record = match state.store.get_scheduled_task(&task.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    crate::automation_hub::publish_task(&state.automation_hub, &record.task);
    state.automation_hub.publish(HubEvent::BotsChanged);
    Ok(schedule_from_record(record))
}

/// `bots.schedules.upsert`: saves one of the bot's schedules and returns it.
async fn upsert_schedule(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotScheduleUpsertInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let schedule = match save_bot_schedule(state, input).await {
        Ok(schedule) => schedule,
        Err(err) => return Err(err),
    };
    serialize(BotScheduleMutationResult { schedule })
}

/// Deletes one saved bot schedule. `Some(bot_id)` additionally requires the task to belong to
/// that bot, so a bot can only delete its own.
pub(crate) async fn delete_bot_schedule(
    state: &Arc<DaemonState>,
    bot_id: Option<&str>,
    task_id: &str,
) -> Result<(), RpcError> {
    let record = match state.store.get_scheduled_task(task_id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    let owner = match record.bot_id.as_deref() {
        Some(owner) => owner,
        None => {
            return Err(RpcError {
                code: "invalid_params".to_string(),
                message: "That task is not a bot schedule.".to_string(),
            });
        }
    };
    if let Some(bot_id) = bot_id
        && owner != bot_id
    {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "That schedule does not belong to this bot.".to_string(),
        });
    }
    match state.store.delete_scheduled_task(task_id).await {
        Ok(()) => {
            state
                .automation_hub
                .publish(HubEvent::ScheduledTaskRemoved(task_id.to_string()));
            state.automation_hub.publish(HubEvent::BotsChanged);
            Ok(())
        }
        Err(err) => Err(map_core_error(err)),
    }
}

/// `bots.schedules.delete`: removes one of the bot's schedules.
async fn delete_schedule(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotScheduleDeleteInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    match delete_bot_schedule(state, None, &input.id).await {
        Ok(()) => serialize(BotScheduleDeleteResult { id: input.id }),
        Err(err) => Err(err),
    }
}

/// `bots.schedules.runNow`: wakes the bot for one of its schedules at once, leaving the
/// schedule itself alone.
async fn run_schedule_now(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotScheduleRunNowInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let record = match state.store.get_scheduled_task(&input.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    if record.bot_id.is_none() {
        return Err(RpcError {
            code: "invalid_params".to_string(),
            message: "That task is not a bot schedule.".to_string(),
        });
    }
    match crate::automation_rpc::run_task_now(state, &input.id).await {
        Ok(task) => serialize(BotScheduleMutationResult {
            schedule: BotSchedule {
                task,
                runs_in: record.bot_runs_in,
                results_to: record.bot_results_to,
            },
        }),
        Err(err) => Err(err),
    }
}

/// `bots.runNow`: starts a manual run in a fresh chat, with the caller's prompt or the default.
async fn run_now(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotRunNowInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let prompt = match input.prompt {
        Some(prompt) if !prompt.trim().is_empty() => prompt,
        _ => DEFAULT_RUN_NOW_PROMPT.to_string(),
    };
    let request = crate::bot_runner::BotRunRequest {
        bot_id: input.id,
        prompt,
        runs_in: BotRunsIn::NewChat,
        results_to: BotResultsTo::Chat,
        automation_id: None,
        event: Some(crate::bot_preamble::BotEvent {
            source: "manual".to_string(),
            kind: "run_now".to_string(),
            subject: None,
            facts: Vec::new(),
            untrusted: None,
        }),
    };
    match crate::bot_runner::start_bot_run(state, request).await {
        Ok(run) => serialize(BotRunNowResult { run }),
        // An admission refusal is something the caller can fix, such as a paused bot.
        Err(message) => Err(RpcError {
            code: "invalid_params".to_string(),
            message,
        }),
    }
}

/// One saved automation as the event-trigger shape, or `None` when it is not exactly one
/// `RunBot` action (a row the bot's page cannot show or save).
fn event_trigger_from_record(record: AutomationRecord) -> Option<BotEventTrigger> {
    let mut actions = record.actions.into_iter();
    let Some(AutomationAction::RunBot {
        prompt,
        runs_in,
        results_to,
        ..
    }) = actions.next()
    else {
        tracing::warn!(automation_id = %record.automation.id, "bot automation is not a run_bot action");
        return None;
    };
    if actions.next().is_some() {
        tracing::warn!(automation_id = %record.automation.id, "bot automation has more than one action");
        return None;
    }
    Some(BotEventTrigger {
        automation: record.automation,
        prompt,
        runs_in,
        results_to,
    })
}

/// `bots.eventTriggers.list`: the bot's own event triggers.
async fn list_event_triggers(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotEventTriggersListInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    let records = match state.store.list_bot_automations(&bot.id).await {
        Ok(records) => records,
        Err(err) => return Err(map_core_error(err)),
    };
    serialize(BotEventTriggersListResult {
        triggers: records
            .into_iter()
            .filter_map(event_trigger_from_record)
            .collect(),
    })
}

/// `bots.eventTriggers.upsert`: saves a `RunBot` automation owned by the bot, so an event wakes
/// the bot instead of acting on a thread.
async fn upsert_event_trigger(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotEventTriggerUpsertInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let bot = match get_bot(state, &input.bot_id).await {
        Ok(bot) => bot,
        Err(err) => return Err(err),
    };
    if input.name.trim().is_empty() {
        return Err(invalid_params("An event trigger needs a name."));
    }
    if input.prompt.trim().is_empty() {
        return Err(invalid_params("An event trigger needs a prompt."));
    }
    // An edit may only change one of this bot's own triggers.
    if let Some(id) = input.id.as_deref() {
        let existing = match state.store.get_automation(id).await {
            Ok(record) => record,
            Err(err) => return Err(map_core_error(err)),
        };
        match existing.bot_id.as_deref() {
            Some(owner) if owner == bot.id.as_str() => {}
            _ => {
                return Err(invalid_params(
                    "That event trigger does not belong to this bot.",
                ));
            }
        }
    }
    let runs_in = match input.runs_in {
        Some(runs_in) => runs_in,
        None => BotRunsIn::default(),
    };
    let results_to = match input.results_to {
        Some(results_to) => results_to,
        None => BotResultsTo::default(),
    };
    let upsert = AutomationUpsertInput {
        id: input.id,
        // Any project scoping is a condition, so a trigger can be one bot's for every project.
        project_id: None,
        name: input.name,
        enabled: input.enabled,
        trigger: input.trigger,
        conditions: input.conditions,
        actions: vec![AutomationAction::RunBot {
            bot_id: bot.id.clone(),
            prompt: input.prompt,
            runs_in,
            results_to,
        }],
        max_iterations: None,
    };
    let automation = match crate::automation_rpc::save_automation(state, upsert).await {
        Ok(automation) => automation,
        Err(err) => return Err(err),
    };
    if let Err(err) = state
        .store
        .set_automation_bot(&automation.id, &bot.id)
        .await
    {
        return Err(map_core_error(err));
    }
    // The save's result is re-read so it carries the bot binding just written.
    let record = match state.store.get_automation(&automation.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    let trigger = match event_trigger_from_record(record) {
        Some(trigger) => trigger,
        None => {
            return Err(internal_error(
                "the saved trigger is not a run_bot action".to_string(),
            ));
        }
    };
    state.automation_hub.publish(HubEvent::BotsChanged);
    serialize(BotEventTriggerMutationResult { trigger })
}

/// `bots.eventTriggers.delete`: removes one of the bot's own event triggers.
async fn delete_event_trigger(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotEventTriggerDeleteInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let record = match state.store.get_automation(&input.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    if record.bot_id.is_none() {
        return Err(invalid_params(
            "That automation is not a bot event trigger.",
        ));
    }
    match state.store.delete_automation(&input.id).await {
        Ok(()) => {
            state.automation_hub.reset_runs(&input.id);
            state
                .automation_hub
                .publish(HubEvent::AutomationRemoved(input.id.clone()));
            state.automation_hub.publish(HubEvent::BotsChanged);
            serialize(BotEventTriggerDeleteResult { id: input.id })
        }
        Err(err) => Err(map_core_error(err)),
    }
}

/// `bots.eventTriggers.runNow`: wakes the bot for one of its triggers at once, leaving the
/// trigger's record of events alone.
async fn run_event_trigger_now(state: &Arc<DaemonState>, params: Value) -> Result<Value, RpcError> {
    let input: BotEventTriggerRunNowInput = match parse(params) {
        Ok(input) => input,
        Err(err) => return Err(err),
    };
    let record = match state.store.get_automation(&input.id).await {
        Ok(record) => record,
        Err(err) => return Err(map_core_error(err)),
    };
    if record.bot_id.is_none() {
        return Err(invalid_params(
            "That automation is not a bot event trigger.",
        ));
    }
    match crate::automation_rpc::run_automation_now(
        state,
        AutomationRunNowInput {
            id: input.id.clone(),
            thread_id: None,
        },
    )
    .await
    {
        // `run_automation_now` records the run; the trigger is re-read so its run count is fresh.
        Ok(_run) => match state.store.get_automation(&input.id).await {
            Ok(record) => match event_trigger_from_record(record) {
                Some(trigger) => serialize(BotEventTriggerMutationResult { trigger }),
                None => Err(internal_error(
                    "the triggered automation is not a run_bot action".to_string(),
                )),
            },
            Err(err) => Err(map_core_error(err)),
        },
        Err(err) => Err(err),
    }
}

/// Dispatches one `bots.*` RPC. `reply_tx`/`req_seq` are for the streaming methods.
pub(crate) async fn dispatch(
    state: &Arc<DaemonState>,
    method: &str,
    params: Value,
    reply_tx: &mpsc::WeakSender<WsOutbound>,
    req_seq: u64,
    subs: &crate::ws::ConnectionSubscriptions,
) -> Result<Value, RpcError> {
    match method {
        "bots.subscribe" => {
            let snapshot = match bots_snapshot(state).await {
                Ok(snapshot) => snapshot,
                Err(err) => return Err(err),
            };
            crate::automation_rpc::spawn_topic_forwarder(
                state,
                reply_tx,
                subs,
                req_seq,
                TOPIC_BOTS,
                |event| matches!(event, HubEvent::BotsChanged),
                |state| async move {
                    match bots_snapshot(&state).await {
                        Ok(snapshot) => serde_json::to_value(snapshot).ok(),
                        Err(_) => None,
                    }
                },
            );
            serialize(snapshot)
        }
        "bots.templates" => list_templates(),
        "bots.create" => create_bot(state, params).await,
        "bots.update" => update_bot(state, params).await,
        "bots.setPaused" => set_paused(state, params).await,
        "bots.delete" => delete_bot(state, params).await,
        "bots.readHome" => read_home(state, params).await,
        "bots.writeHome" => write_home(state, params).await,
        "bots.skills.list" => list_skills(state, params).await,
        "bots.skills.write" => write_skill(state, params).await,
        "bots.skills.delete" => delete_skill(state, params).await,
        "bots.chats.list" => list_chats(state, params).await,
        "bots.chats.new" => new_chat(state, params).await,
        "bots.schedules.list" => list_schedules(state, params).await,
        "bots.schedules.upsert" => upsert_schedule(state, params).await,
        "bots.schedules.delete" => delete_schedule(state, params).await,
        "bots.schedules.runNow" => run_schedule_now(state, params).await,
        "bots.runs.list" => list_runs(state, params).await,
        "bots.runNow" => run_now(state, params).await,
        "bots.items.list" => list_items(state, params).await,
        "bots.items.show" => show_item(state, params).await,
        "bots.items.setStatus" => set_item_status(state, params).await,
        "bots.items.comment" => comment_item(state, params).await,
        "bots.items.answer" => answer_item(state, params).await,
        "bots.eventTriggers.list" => list_event_triggers(state, params).await,
        "bots.eventTriggers.upsert" => upsert_event_trigger(state, params).await,
        "bots.eventTriggers.delete" => delete_event_trigger(state, params).await,
        "bots.eventTriggers.runNow" => run_event_trigger_now(state, params).await,
        other => Err(RpcError {
            code: "internal_error".to_string(),
            message: format!("no bots handler for {other}"),
        }),
    }
}
