use std::collections::{HashMap, hash_map::Entry};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use kingscode_ssh::{
    DiscoveredHost, EnsureOptions, EnsureOutcome, PasswordPromptRequest, PasswordPrompter,
    SshBootstrap, SshManager, SshManagerConfig, SshTarget,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, EventTarget, Manager};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::LocalPreviewPort;
use crate::preview::MAIN_WEBVIEW_LABEL;

const SSH_PROGRAM: &str = "ssh";
const PASSWORD_PROMPT_EVENT: &str = "kingscode://ssh-password-prompt";
const PASSWORD_PROMPT_SETTLED_EVENT: &str = "kingscode://ssh-password-prompt-settled";

type PasswordSender = oneshot::Sender<Option<String>>;
type PasswordReceiver = oneshot::Receiver<Option<String>>;

#[derive(Default)]
struct PendingPrompts {
    closed: bool,
    // Keep the entry after taking the sender so only the first settlement emits an event.
    requests: HashMap<String, Option<PasswordSender>>,
}

#[derive(Default)]
struct PasswordPrompts(Mutex<PendingPrompts>);

impl PasswordPrompts {
    fn begin(&self, request_id: &str) -> Option<PasswordReceiver> {
        let mut pending = self.0.lock();
        if pending.closed {
            return None;
        }
        let Entry::Vacant(entry) = pending.requests.entry(request_id.to_owned()) else {
            return None;
        };
        let (sender, receiver) = oneshot::channel();
        entry.insert(Some(sender));
        Some(receiver)
    }

    fn resolve(&self, request_id: &str, password: Option<String>) {
        let sender = self
            .0
            .lock()
            .requests
            .get_mut(request_id)
            .and_then(Option::take);
        if let Some(sender) = sender {
            let _ = sender.send(password);
        }
    }

    async fn wait(
        &self,
        request_id: &str,
        receiver: PasswordReceiver,
        deadline: Instant,
    ) -> Option<String> {
        tokio::select! {
            biased;
            () = tokio::time::sleep_until(deadline) => {
                self.resolve(request_id, None);
                None
            }
            result = receiver => result.ok().flatten(),
        }
    }

    fn settled(&self, request_id: &str, emit: impl FnOnce()) {
        let removed = self.0.lock().requests.remove(request_id);
        if removed.is_some() {
            drop(removed);
            emit();
        }
    }

    fn close(&self) {
        let mut pending = self.0.lock();
        pending.closed = true;
        for sender in pending.requests.values_mut() {
            let _ = sender.take();
        }
    }
}

struct TauriPasswordPrompter {
    app: tauri::AppHandle,
    prompts: Arc<PasswordPrompts>,
}

impl PasswordPrompter for TauriPasswordPrompter {
    fn prompt(
        &self,
        request: PasswordPromptRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> {
        let app = self.app.clone();
        let prompts = Arc::clone(&self.prompts);
        Box::pin(async move {
            let Ok(expires_at) = request.expires_at.parse::<Timestamp>() else {
                return None;
            };
            let Ok(remaining) = Duration::try_from(expires_at.duration_since(Timestamp::now()))
            else {
                return None;
            };
            let deadline = Instant::now() + remaining;
            let Some(receiver) = prompts.begin(&request.request_id) else {
                return None;
            };
            if app
                .emit_to(
                    EventTarget::webview(MAIN_WEBVIEW_LABEL),
                    PASSWORD_PROMPT_EVENT,
                    &request,
                )
                .is_err()
            {
                prompts.resolve(&request.request_id, None);
                return None;
            }
            prompts.wait(&request.request_id, receiver, deadline).await
        })
    }

    fn settled(&self, request_id: &str) {
        self.prompts.settled(request_id, || {
            let _ = self.app.emit_to(
                EventTarget::webview(MAIN_WEBVIEW_LABEL),
                PASSWORD_PROMPT_SETTLED_EVENT,
                request_id,
            );
        });
    }
}

pub struct SshState {
    manager: SshManager,
    prompts: Arc<PasswordPrompts>,
}

impl SshState {
    pub fn new(app: &tauri::AppHandle) -> Self {
        // OpenSSH control sockets have a short path limit on macOS.
        #[cfg(unix)]
        let control_dir = PathBuf::from(format!(
            "/tmp/{}-ssh-{}",
            app.config().identifier,
            nix::unistd::geteuid()
        ));
        #[cfg(not(unix))]
        let control_dir = std::env::temp_dir().join("kingscode-ssh");

        let prompts = Arc::new(PasswordPrompts::default());
        let manager = SshManager::new(
            SshManagerConfig {
                ssh_program: PathBuf::from(SSH_PROGRAM),
                control_dir,
                app_version: app.package_info().version.to_string(),
                asset_base_url: std::env::var("KINGSCODE_SSH_ASSET_BASE").ok(),
                local_hostname: match sysinfo::System::host_name() {
                    Some(hostname) => hostname,
                    None => "KingsCode Desktop".to_owned(),
                },
                ssh_config_file: None,
                remote_env: Vec::new(),
            },
            Arc::new(TauriPasswordPrompter {
                app: app.clone(),
                prompts: Arc::clone(&prompts),
            }),
        );
        Self { manager, prompts }
    }
}

pub async fn shutdown(app: &tauri::AppHandle) {
    if let Some(state) = app.try_state::<SshState>() {
        state.prompts.close();
        state.manager.shutdown().await;
    }
}

#[tauri::command]
pub async fn discover_ssh_hosts(app: tauri::AppHandle) -> Result<Vec<DiscoveredHost>, String> {
    #[cfg(windows)]
    {
        let _ = app;
        Err("SSH environments are unsupported on Windows.".to_owned())
    }
    #[cfg(not(windows))]
    {
        let home = app.path().home_dir().map_err(|error| error.to_string());
        home.map(|home| kingscode_ssh::discover_hosts(&home))
    }
}

#[tauri::command]
pub async fn resolve_ssh_host(alias: String) -> Result<SshTarget, String> {
    kingscode_ssh::resolve_host(Path::new(SSH_PROGRAM), &alias)
        .await
        .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshEnsureOptions {
    #[serde(default)]
    issue_pairing_token: bool,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum SshEnsureResult {
    Ready(SshBootstrap),
    PromptCancelled {
        #[serde(rename = "type")]
        kind: &'static str,
        message: String,
    },
}

#[tauri::command]
pub async fn ensure_ssh_environment(
    state: tauri::State<'_, SshState>,
    target: SshTarget,
    options: Option<SshEnsureOptions>,
) -> Result<SshEnsureResult, String> {
    let issue_pairing_token = options.is_some_and(|options| options.issue_pairing_token);
    state
        .manager
        .ensure(
            &target,
            EnsureOptions {
                issue_pairing_token,
            },
        )
        .await
        .map(|outcome| match outcome {
            EnsureOutcome::Ready(bootstrap) => SshEnsureResult::Ready(bootstrap),
            EnsureOutcome::PromptCancelled { message } => SshEnsureResult::PromptCancelled {
                kind: "ssh-password-prompt-cancelled",
                message,
            },
        })
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn disconnect_ssh_environment(
    state: tauri::State<'_, SshState>,
    target: SshTarget,
) -> Result<(), String> {
    state
        .manager
        .disconnect(&target)
        .await
        .map_err(|error| error.to_string())
}

/// Opens or reuses a loopback forward to a preview on an already connected SSH target.
#[tauri::command]
pub(crate) async fn open_ssh_preview_forward(
    state: tauri::State<'_, SshState>,
    target: SshTarget,
    remote_port: u16,
    remote_host: Option<String>,
) -> Result<LocalPreviewPort, String> {
    state
        .manager
        .open_preview_forward_at(&target, remote_port, remote_host.as_deref())
        .await
        .map(|local_port| LocalPreviewPort { local_port })
        .map_err(|error| error.to_string())
}

/// Closes a loopback preview forward for the SSH target, if present.
#[tauri::command]
pub(crate) async fn close_ssh_preview_forward(
    state: tauri::State<'_, SshState>,
    target: SshTarget,
    local_port: u16,
) -> Result<(), String> {
    state
        .manager
        .close_preview_forward(&target, local_port)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn resolve_ssh_password_prompt(
    state: tauri::State<'_, SshState>,
    request_id: String,
    password: Option<String>,
) {
    state.prompts.resolve(&request_id, password);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test]
    async fn resolves_once_with_the_first_response() {
        let prompts = PasswordPrompts::default();
        let Some(receiver) = prompts.begin("request") else {
            panic!("new request must have a receiver");
        };
        prompts.resolve("request", Some("response".to_owned()));
        prompts.resolve("request", Some("duplicate".to_owned()));
        let result = prompts
            .wait("request", receiver, Instant::now() + Duration::from_secs(1))
            .await;
        assert_eq!(result.as_deref(), Some("response"));
    }

    #[tokio::test]
    async fn resolves_to_none_at_the_deadline() {
        let prompts = PasswordPrompts::default();
        let Some(receiver) = prompts.begin("request") else {
            panic!("new request must have a receiver");
        };
        let result = prompts.wait("request", receiver, Instant::now()).await;
        assert_eq!(result, None);
        assert!(matches!(
            prompts.0.lock().requests.get("request"),
            Some(None)
        ));
    }

    #[tokio::test]
    async fn ignores_unknown_ids_and_accepts_cancellation() {
        let prompts = PasswordPrompts::default();
        let Some(mut receiver) = prompts.begin("request") else {
            panic!("new request must have a receiver");
        };
        prompts.resolve("unknown", Some("response".to_owned()));
        assert!(matches!(
            receiver.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        prompts.resolve("request", None);
        assert_eq!(receiver.await.ok(), Some(None));
    }

    #[tokio::test]
    async fn emits_settlement_once_and_releases_an_abandoned_receiver() {
        let prompts = PasswordPrompts::default();
        let Some(receiver) = prompts.begin("request") else {
            panic!("new request must have a receiver");
        };
        let emitted = Cell::new(0);
        let emit = || emitted.set(emitted.get() + 1);
        prompts.settled("unknown", emit);
        prompts.settled("request", emit);
        prompts.settled("request", emit);
        assert_eq!(emitted.get(), 1);
        assert!(receiver.await.is_err());
    }

    #[tokio::test]
    async fn closes_pending_prompts_for_shutdown() {
        let prompts = PasswordPrompts::default();
        let Some(receiver) = prompts.begin("request") else {
            panic!("new request must have a receiver");
        };
        prompts.close();
        assert!(receiver.await.is_err());
        assert!(prompts.begin("new-request").is_none());
    }
}
