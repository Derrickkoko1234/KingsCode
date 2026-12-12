//! Bots: named long-lived helpers with their own instructions, memory, and chats, plus the
//! notification inbox bots and automations write to.
//!
//! Bots are not automations: an automation reacts to an event, while a bot keeps a role, a
//! memory, and a set of chats across many runs. These shapes are the wire model only; the
//! `bots.*` and `notifications.*` RPCs and their store code live elsewhere.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::automation::{
    Automation, AutomationCondition, AutomationTrigger, ScheduledTask, ScheduledTaskUpsertSchedule,
    TaskModelSelection,
};
use crate::domain::{RuntimeMode, Thread};

// ---------------------------------------------------------------------------------------------
// Shared settings
// ---------------------------------------------------------------------------------------------

/// The look of a bot's drawn avatar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotAvatarStyle {
    /// A glowing sphere that breathes.
    #[default]
    Orb,
    /// A soft shape that slowly changes form.
    Blob,
    /// A rounded face that blinks.
    Face,
    /// A small cluster of dots that pulse in turn.
    Dots,
    /// A retro CRT screen with expressive terminal glyphs.
    Terminal,
    /// A sweeping radar sentinel with sonar blips.
    Radar,
    /// A rotating geometric prism crystal.
    Prism,
    /// The animated KingsCode robot.
    Kingsbot,
}

/// The physical shape of a bot avatar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "PascalCase")]
#[ts(export)]
pub enum BotAvatarShape {
    ClassicPod,
    ByteBox,
    AegisMech,
    NekoCore,
    OrbiHalo,
}

/// The surface finish of a bot avatar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "PascalCase")]
#[ts(export)]
pub enum BotAvatarFinish {
    SatinGraphite,
    PearlWhite,
    MidnightCobalt,
    RoyalGold,
    RetroCRT,
}

/// A bot's avatar: a drawn style, its main color, and a seed that varies the details. Avatars
/// saved before styles existed (an emoji and a color) read as an orb in their color.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotAvatar {
    #[serde(default)]
    pub style: BotAvatarStyle,
    /// A `#rrggbb` color.
    pub color: String,
    /// Varies the shape, so two bots with the same style and color still look different.
    #[serde(default)]
    pub seed: u32,
    /// Optional physical shape for avatars that support it.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bot_shape: Option<BotAvatarShape>,
    /// Optional surface finish for avatars that support it.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub finish: Option<BotAvatarFinish>,
}

#[cfg(test)]
mod avatar_tests {
    use super::{BotAvatar, BotAvatarFinish, BotAvatarShape, BotAvatarStyle};

    #[test]
    fn avatar_preserves_legacy_json_and_round_trips_new_options() {
        let legacy = r##"{"color":"#123456"}"##;
        let decoded: BotAvatar = match serde_json::from_str(legacy) {
            Ok(avatar) => avatar,
            Err(error) => panic!("failed to decode legacy avatar: {error}"),
        };
        assert_eq!(decoded.style, BotAvatarStyle::Orb);
        assert_eq!(decoded.seed, 0);
        assert_eq!(decoded.bot_shape, None);
        assert_eq!(decoded.finish, None);

        let encoded_legacy = match serde_json::to_value(&decoded) {
            Ok(value) => value,
            Err(error) => panic!("failed to encode legacy avatar: {error}"),
        };
        assert!(encoded_legacy.get("botShape").is_none());
        assert!(encoded_legacy.get("finish").is_none());

        let avatar = BotAvatar {
            bot_shape: Some(BotAvatarShape::NekoCore),
            finish: Some(BotAvatarFinish::RetroCRT),
            ..decoded
        };
        let encoded = match serde_json::to_value(&avatar) {
            Ok(value) => value,
            Err(error) => panic!("failed to encode avatar: {error}"),
        };
        assert_eq!(
            encoded.get("botShape").and_then(|value| value.as_str()),
            Some("NekoCore")
        );
        assert_eq!(
            encoded.get("finish").and_then(|value| value.as_str()),
            Some("RetroCRT")
        );
        let round_trip: BotAvatar = match serde_json::from_value(encoded) {
            Ok(avatar) => avatar,
            Err(error) => panic!("failed to decode avatar: {error}"),
        };
        assert_eq!(round_trip, avatar);
    }
}

/// What a bot does when its model hits a usage limit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotFallback {
    /// Backup models, tried in order once the bot's main model hits its usage limit.
    pub models: Vec<TaskModelSelection>,
    /// When every model is at its limit, wait for the first one to reset and try again
    /// instead of giving up on the run.
    pub wait_for_reset: bool,
}

impl Default for BotFallback {
    fn default() -> Self {
        Self {
            models: Vec::new(),
            wait_for_reset: true,
        }
    }
}

/// The GitHub tools a bot may use: reading is harmless, writing changes the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotGithubTools {
    pub read: bool,
    pub write: bool,
}

impl Default for BotGithubTools {
    fn default() -> Self {
        Self {
            read: true,
            write: false,
        }
    }
}

/// The code tools a bot may use. Workers are separate agent runs, so they stay off by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotCodeTools {
    pub workers: bool,
}

/// What a bot may reach: GitHub, code tools, MCP servers, and the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotTools {
    pub github: BotGithubTools,
    pub code: BotCodeTools,
    /// MCP servers the bot may use, by name.
    pub mcp_servers: Vec<String>,
    /// Whether the bot may use the daemon's own host MCP servers.
    pub host_mcp_servers: bool,
    /// Whether the bot's processes get network access.
    pub network: bool,
}

impl Default for BotTools {
    fn default() -> Self {
        Self {
            github: BotGithubTools::default(),
            code: BotCodeTools::default(),
            mcp_servers: Vec::new(),
            host_mcp_servers: false,
            network: true,
        }
    }
}

/// The sound a bot's notifications play.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotNotificationTone {
    /// Two soft rising notes.
    #[default]
    Chime,
    /// One short, bright note.
    Ping,
    /// A ringing bell.
    Bell,
    /// A quick, light pop.
    Bubble,
}

/// When a bot tells the user about its work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotNotificationPolicy {
    /// A run finished what it set out to do.
    pub task_complete: bool,
    /// The bot needs the user before it can continue.
    pub needs_you: bool,
    /// A run failed or stopped short.
    pub could_not_finish: bool,
    /// Use the desktop's native notifications.
    pub native: bool,
    /// Play a sound with the notification.
    pub sound: bool,
    /// Which sound to play.
    pub tone: BotNotificationTone,
}

impl Default for BotNotificationPolicy {
    fn default() -> Self {
        Self {
            task_complete: true,
            needs_you: true,
            could_not_finish: true,
            native: true,
            sound: true,
            tone: BotNotificationTone::default(),
        }
    }
}

/// How much a bot may run at once and in total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(export)]
pub struct BotLimits {
    #[ts(type = "number")]
    pub max_concurrent_runs: i64,
    #[ts(type = "number")]
    pub max_runs_per_hour: i64,
    #[ts(type = "number")]
    pub max_runtime_seconds: i64,
    #[ts(type = "number")]
    pub max_workers_per_run: i64,
    /// Pause the bot after this many failed runs in a row; `0` never pauses it.
    #[ts(type = "number")]
    pub stop_after_consecutive_failures: i64,
}

impl Default for BotLimits {
    fn default() -> Self {
        Self {
            max_concurrent_runs: 2,
            max_runs_per_hour: 20,
            max_runtime_seconds: 1800,
            max_workers_per_run: 4,
            stop_after_consecutive_failures: 3,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Bots
// ---------------------------------------------------------------------------------------------

/// One bot, as the UI lists and edits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Bot {
    pub id: String,
    /// Stable URL and mention name; unique across bots.
    pub slug: String,
    pub name: String,
    /// What the bot is for, in the user's words.
    pub purpose: String,
    pub avatar: Option<BotAvatar>,
    /// The template the bot was created from, if any.
    pub template_id: Option<String>,
    /// Projects the bot works in; empty means every project.
    pub project_ids: Vec<String>,
    /// The bot's main model, with its reasoning level in `options`.
    pub model_selection: TaskModelSelection,
    /// The backup models runs switch to when the main model hits its usage limit.
    pub fallback: BotFallback,
    pub runtime_mode: RuntimeMode,
    pub tools: BotTools,
    pub notifications: BotNotificationPolicy,
    pub limits: BotLimits,
    /// The bot's home chat thread, created on its first run.
    pub home_thread_id: Option<String>,
    /// The folder the bot's home files live in.
    pub home_path: String,
    /// True until the bot's first run; the UI shows setup hints until then.
    pub first_run: bool,
    pub paused: bool,
    /// Why the bot cannot run regardless of `paused`.
    pub disabled_reason: Option<String>,
    #[ts(type = "number")]
    pub consecutive_failures: i64,
    /// Where the user filed the bot in the sidebar.
    #[ts(type = "number | null")]
    pub sidebar_order: Option<i64>,
    /// ISO 8601.
    pub created_at: String,
    /// ISO 8601.
    pub updated_at: String,
}

/// Which of a bot's home files a read or write touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotHomeFile {
    /// The bot's instructions: who it is and how it works.
    Soul,
    /// What the bot has learned and should remember.
    Memory,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotListResult {
    pub bots: Vec<Bot>,
}

/// Where a starter bot sits in the template gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotTemplateCategory {
    Coding,
    Releases,
    Planning,
    Personal,
}

/// One trigger a template creates for its bot, saved off until the owner turns it on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotTemplateSchedule {
    pub title: String,
    pub prompt: String,
    pub schedule: ScheduledTaskUpsertSchedule,
    pub runs_in: BotRunsIn,
    pub results_to: BotResultsTo,
}

/// One event trigger a template creates for its bot, saved off until the owner turns it on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotTemplateEventTrigger {
    pub name: String,
    pub prompt: String,
    pub trigger: AutomationTrigger,
    pub runs_in: BotRunsIn,
    pub results_to: BotResultsTo,
}

/// One starter bot in the gallery: what it is for, and the triggers it comes with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotTemplate {
    pub id: String,
    pub name: String,
    pub category: BotTemplateCategory,
    /// One sentence for the gallery card.
    pub summary: String,
    pub avatar: BotAvatar,
    /// When the bot wakes up, in plain words.
    pub wakes_on: String,
    pub schedules: Vec<BotTemplateSchedule>,
    pub event_triggers: Vec<BotTemplateEventTrigger>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotTemplatesResult {
    pub templates: Vec<BotTemplate>,
}

/// `bots.create`: every setting not given gets the bot defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotCreateInput {
    pub name: String,
    #[serde(default)]
    #[ts(optional)]
    pub purpose: Option<String>,
    /// Optional initial SOUL.md content; when set, overrides the default seed.
    #[serde(default)]
    #[ts(optional)]
    pub soul: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub avatar: Option<BotAvatar>,
    /// The template to start from; omitted creates a blank bot.
    #[serde(default)]
    #[ts(optional)]
    pub template_id: Option<String>,
    /// The template's triggers to create switched on, by schedule title or event trigger name.
    /// Every other trigger the template brings is created off.
    #[serde(default)]
    #[ts(optional)]
    pub enabled_template_triggers: Option<Vec<String>>,
    /// Omitted or empty: a global bot.
    #[serde(default)]
    #[ts(optional)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub model_selection: Option<TaskModelSelection>,
    #[serde(default)]
    #[ts(optional)]
    pub fallback: Option<BotFallback>,
    #[serde(default)]
    #[ts(optional)]
    pub runtime_mode: Option<RuntimeMode>,
}

/// `bots.update`: omitted fields keep their stored value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotUpdateInput {
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub purpose: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub avatar: Option<BotAvatar>,
    #[serde(default)]
    #[ts(optional)]
    pub project_ids: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional)]
    pub model_selection: Option<TaskModelSelection>,
    #[serde(default)]
    #[ts(optional)]
    pub fallback: Option<BotFallback>,
    #[serde(default)]
    #[ts(optional)]
    pub runtime_mode: Option<RuntimeMode>,
    #[serde(default)]
    #[ts(optional)]
    pub tools: Option<BotTools>,
    #[serde(default)]
    #[ts(optional)]
    pub notifications: Option<BotNotificationPolicy>,
    #[serde(default)]
    #[ts(optional)]
    pub limits: Option<BotLimits>,
    #[serde(default)]
    #[ts(optional)]
    pub sidebar_order: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotMutationResult {
    pub bot: Bot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSetPausedInput {
    pub id: String,
    pub paused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotDeleteInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotDeleteResult {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotReadHomeInput {
    pub id: String,
    pub file: BotHomeFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotReadHomeResult {
    pub file: BotHomeFile,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotWriteHomeInput {
    pub id: String,
    pub file: BotHomeFile,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotWriteHomeResult {
    pub file: BotHomeFile,
}

/// One markdown playbook in a bot's `skills/` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkill {
    /// Safe file name ending in `.md`, e.g. `pr-review-checklist.md`.
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillsListInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillsListResult {
    pub skills: Vec<BotSkill>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillWriteInput {
    pub id: String,
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillWriteResult {
    pub skill: BotSkill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillDeleteInput {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSkillDeleteResult {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotChatsListInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotChatsListResult {
    /// The bot's home chat; null before its first run.
    pub home_thread_id: Option<String>,
    /// The bot's chats, newest first.
    pub threads: Vec<Thread>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotChatsNewInput {
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotChatsNewResult {
    pub thread: Thread,
}

// ---------------------------------------------------------------------------------------------
// Bot runs
// ---------------------------------------------------------------------------------------------

/// Which of a bot's chats a triggered run writes to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotRunsIn {
    /// A fresh chat for this run.
    #[default]
    NewChat,
    /// The bot's home chat, so its work stays in one place.
    HomeChat,
}

/// Where a run with something to say leaves it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotResultsTo {
    /// The chat the run wrote to.
    #[default]
    Chat,
    /// The notification inbox.
    Notification,
    /// Nowhere; the run only records its outcome.
    None,
}

/// How far one wake-up of a bot has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotRunStatus {
    Queued,
    Running,
    /// The run finished and has something to show.
    Done,
    /// The run finished and had nothing worth reporting.
    Quiet,
    Failed,
    Cancelled,
}

/// One wake-up of a bot: a turn in one of its chats started by a trigger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRun {
    pub id: String,
    pub bot_id: String,
    /// The automation that triggered the run, if one did.
    pub automation_id: Option<String>,
    /// The chat the run wrote to; null until it starts one.
    pub thread_id: Option<String>,
    /// What the run is about, in the user's words.
    pub subject: Option<String>,
    pub status: BotRunStatus,
    pub summary: Option<String>,
    pub error: Option<String>,
    /// The agent the run's last turn ran on; null until a turn starts.
    pub agent_id: Option<String>,
    /// The model the run's last turn ran on, when one was chosen.
    pub model: Option<String>,
    /// True when the main model was at its usage limit and the run used a backup.
    pub used_backup: bool,
    /// ISO 8601.
    pub started_at: String,
    /// ISO 8601; null while the run is still going.
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRunsListInput {
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    #[ts(type = "number")]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRunsListResult {
    /// The bot's runs, newest first.
    pub runs: Vec<BotRun>,
}

/// `bots.runNow`: start a run at once, optionally with the prompt to use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRunNowInput {
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotRunNowResult {
    pub run: BotRun,
}

// ---------------------------------------------------------------------------------------------
// Bot items
// ---------------------------------------------------------------------------------------------

/// Where one of a bot's tracked commitments stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum BotItemStatus {
    /// Agreed to, not started.
    Planned,
    /// The bot is on it now.
    Working,
    /// Waiting on something that is not the user.
    Waiting,
    /// The bot is blocked on the user's answer.
    NeedsYou,
    Done,
    Canceled,
}

impl BotItemStatus {
    /// True once the item is over and no longer on the bot's plate.
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

/// The question an item asks the user, with the choices the bot suggests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemQuestion {
    pub ask: String,
    pub options: Vec<String>,
    /// One of `options`, when the bot has a preference.
    pub recommended: Option<String>,
}

/// Something related to an item: a chat or a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum BotItemLink {
    Thread { thread_id: String },
    Url { url: String },
}

/// One of a bot's tracked commitments, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItem {
    pub id: String,
    pub bot_id: String,
    /// The bot's own counter for its items; the user reads it as `#12`.
    #[ts(type = "number")]
    pub number: i64,
    pub title: String,
    /// What finishing the item looks like, in the user's words.
    pub done_means: Option<String>,
    pub status: BotItemStatus,
    /// Set exactly when the status is `NeedsYou`.
    pub question: Option<BotItemQuestion>,
    pub links: Vec<BotItemLink>,
    /// Bumped on every change, so a stale edit can be refused.
    #[ts(type = "number")]
    pub version: i64,
    /// ISO 8601.
    pub created_at: String,
    /// ISO 8601.
    pub updated_at: String,
}

/// One change to an item: a comment, a status move, an answer or a new link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemEvent {
    pub id: String,
    pub item_id: String,
    /// `"bot"` or `"user"`.
    pub actor: String,
    /// `"comment"`, `"status"`, `"answer"` or `"link"`.
    pub kind: String,
    pub body: Option<String>,
    /// ISO 8601.
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemsListInput {
    /// The bot id.
    pub id: String,
    #[serde(default)]
    #[ts(optional)]
    pub include_closed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemsListResult {
    /// The bot's open items first, then closed ones when asked for.
    pub items: Vec<BotItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemShowInput {
    /// The item id.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemShowResult {
    pub item: BotItem,
    /// The item's events, oldest first.
    pub events: Vec<BotItemEvent>,
}

/// `bots.items.answer`: answer the item's question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemAnswerInput {
    /// The item id.
    pub id: String,
    pub answer: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemSetStatusInput {
    /// The item id.
    pub id: String,
    pub status: BotItemStatus,
}

/// `bots.items.comment`: add a comment to the item's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemCommentInput {
    /// The item id.
    pub id: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotItemMutationResult {
    pub item: BotItem,
}

// ---------------------------------------------------------------------------------------------
// Bot schedules
// ---------------------------------------------------------------------------------------------

/// One of a bot's time, reminder or webhook triggers: a scheduled task that wakes the bot
/// instead of prompting a project thread, with where its work goes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSchedule {
    pub task: ScheduledTask,
    pub runs_in: BotRunsIn,
    pub results_to: BotResultsTo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSchedulesListInput {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotSchedulesListResult {
    /// The bot's schedules, newest first.
    pub schedules: Vec<BotSchedule>,
}

/// `bots.schedules.upsert`: omitted `id` creates a schedule, otherwise it edits the bot's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotScheduleUpsertInput {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub enabled: bool,
    pub schedule: ScheduledTaskUpsertSchedule,
    #[serde(default)]
    #[ts(optional)]
    pub runs_in: Option<BotRunsIn>,
    #[serde(default)]
    #[ts(optional)]
    pub results_to: Option<BotResultsTo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotScheduleMutationResult {
    pub schedule: BotSchedule,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotScheduleDeleteInput {
    /// The scheduled task id.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotScheduleDeleteResult {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotScheduleRunNowInput {
    /// The scheduled task id.
    pub id: String,
}

// ---------------------------------------------------------------------------------------------
// Bot event triggers
// ---------------------------------------------------------------------------------------------

/// One event that wakes a bot: a saved automation whose single action is `RunBot`. The prompt
/// and where its work goes are read back from that action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTrigger {
    pub automation: Automation,
    pub prompt: String,
    pub runs_in: BotRunsIn,
    pub results_to: BotResultsTo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggersListInput {
    /// The bot id.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggersListResult {
    /// The bot's event triggers, oldest first.
    pub triggers: Vec<BotEventTrigger>,
}

/// `bots.eventTriggers.upsert`: omitted `id` creates a trigger, otherwise it edits the bot's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggerUpsertInput {
    pub bot_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub trigger: AutomationTrigger,
    #[serde(default)]
    pub conditions: Vec<AutomationCondition>,
    pub prompt: String,
    #[serde(default)]
    #[ts(optional)]
    pub runs_in: Option<BotRunsIn>,
    #[serde(default)]
    #[ts(optional)]
    pub results_to: Option<BotResultsTo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggerMutationResult {
    pub trigger: BotEventTrigger,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggerDeleteInput {
    /// The automation id.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggerDeleteResult {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BotEventTriggerRunNowInput {
    /// The automation id.
    pub id: String,
}

// ---------------------------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------------------------

/// How loudly a notification asks for the user's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NotificationLevel {
    Info,
    Success,
    Attention,
    Error,
}

/// What wrote a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum NotificationSourceKind {
    Bot,
    Automation,
    System,
}

/// What a notification's button does when clicked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[ts(export)]
pub enum NotificationAction {
    OpenThread { thread_id: String },
    OpenUrl { url: String },
    OpenBot { bot_id: String },
    OpenItem { bot_id: String, item_id: String },
}

/// One notification in the user's inbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Notification {
    pub id: String,
    pub source_kind: NotificationSourceKind,
    /// The bot, automation, or system record that wrote it.
    pub source_id: Option<String>,
    pub level: NotificationLevel,
    pub title: String,
    pub body: Option<String>,
    pub actions: Vec<NotificationAction>,
    /// The sound the app plays when the notification arrives; null plays none.
    pub sound: Option<BotNotificationTone>,
    /// ISO 8601; null while unread.
    pub read_at: Option<String>,
    /// ISO 8601.
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NotificationListResult {
    pub notifications: Vec<Notification>,
    /// How many of them are unread.
    #[ts(type = "number")]
    pub unread: i64,
}

/// `notifications.markRead`: an empty list marks every notification read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NotificationMarkReadInput {
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NotificationMarkReadResult {
    #[ts(type = "number")]
    pub unread: i64,
}

/// `notifications.act`: run the action at `action_index` on the notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NotificationActInput {
    pub id: String,
    #[ts(type = "number")]
    pub action_index: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NotificationActResult {
    /// The action the daemon ran; null when the notification had no such action.
    pub action: Option<NotificationAction>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_decode_partial_json_and_actions_are_tagged() {
        let limits: BotLimits = match serde_json::from_str("{}") {
            Ok(limits) => limits,
            Err(err) => panic!("expected BotLimits to decode from {{}}: {err}"),
        };
        assert_eq!(limits, BotLimits::default());
        assert_eq!(limits.max_concurrent_runs, 2);
        assert_eq!(limits.max_runs_per_hour, 20);
        assert_eq!(limits.max_runtime_seconds, 1800);
        assert_eq!(limits.max_workers_per_run, 4);
        assert_eq!(limits.stop_after_consecutive_failures, 3);

        let action = NotificationAction::OpenThread {
            thread_id: "t1".to_string(),
        };
        let json = match serde_json::to_string(&action) {
            Ok(json) => json,
            Err(err) => panic!("expected OpenThread to serialize: {err}"),
        };
        assert_eq!(json, r#"{"type":"open_thread","threadId":"t1"}"#);
    }

    #[test]
    fn item_status_and_links_use_the_wire_spelling() {
        let status = match serde_json::to_string(&BotItemStatus::NeedsYou) {
            Ok(json) => json,
            Err(err) => panic!("expected NeedsYou to serialize: {err}"),
        };
        assert_eq!(status, r#""needs_you""#);
        assert!(!BotItemStatus::NeedsYou.is_closed());
        assert!(BotItemStatus::Done.is_closed());
        assert!(BotItemStatus::Canceled.is_closed());

        let link = BotItemLink::Thread {
            thread_id: "t".to_string(),
        };
        let json = match serde_json::to_string(&link) {
            Ok(json) => json,
            Err(err) => panic!("expected a thread link to serialize: {err}"),
        };
        assert_eq!(json, r#"{"type":"thread","threadId":"t"}"#);
    }

    #[test]
    fn run_bot_action_decodes_with_its_defaults() {
        let action: crate::AutomationAction =
            match serde_json::from_str(r#"{"type":"run_bot","botId":"b1","prompt":"p"}"#) {
                Ok(action) => action,
                Err(err) => panic!("expected RunBot to decode: {err}"),
            };
        match action {
            crate::AutomationAction::RunBot {
                bot_id,
                prompt,
                runs_in,
                results_to,
            } => {
                assert_eq!(bot_id, "b1");
                assert_eq!(prompt, "p");
                assert_eq!(runs_in, BotRunsIn::NewChat);
                assert_eq!(results_to, BotResultsTo::Chat);
            }
            other => panic!("expected RunBot, got: {other:?}"),
        }
    }
}
