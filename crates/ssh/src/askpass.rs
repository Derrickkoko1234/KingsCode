//! Private Unix-socket broker for the OpenSSH askpass helper.

use std::collections::HashMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as RoutePath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use parking_lot::Mutex;
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;

use crate::process::io_error;
use crate::{PasswordPromptRequest, PasswordPrompter, SshError, SshTarget};

const PROMPT_TIMEOUT: Duration = Duration::from_secs(120);

struct Session {
    target: SshTarget,
    cancelled: Arc<AtomicBool>,
    closed: watch::Receiver<()>,
}

struct Broker {
    prompter: Arc<dyn PasswordPrompter>,
    sessions: Mutex<HashMap<String, Session>>,
}

pub(crate) struct Askpass {
    broker: Arc<Broker>,
    server: JoinHandle<()>,
    directory: tempfile::TempDir,
    socket: PathBuf,
}

impl Askpass {
    pub(crate) fn start(
        control_dir: &Path,
        prompter: Arc<dyn PasswordPrompter>,
    ) -> Result<Self, SshError> {
        const ACTION: &str = "start the SSH password prompt helper";
        let directory = match tempfile::Builder::new()
            .prefix("ask-")
            .rand_bytes(6)
            .tempdir_in(control_dir)
        {
            Ok(directory) => directory,
            Err(error) => return Err(io_error(ACTION, error)),
        };
        let helper = directory.path().join("p");
        let socket = directory.path().join("s");
        let mut file = match std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&helper)
        {
            Ok(file) => file,
            Err(error) => return Err(io_error(ACTION, error)),
        };
        if let Err(error) = file.set_permissions(std::fs::Permissions::from_mode(0o700)) {
            return Err(io_error(ACTION, error));
        }
        if let Err(error) = file.write_all(include_bytes!("askpass.sh")) {
            return Err(io_error(ACTION, error));
        }
        drop(file);
        let listener = match UnixListener::bind(&socket) {
            Ok(listener) => listener,
            Err(error) => return Err(io_error(ACTION, error)),
        };
        let broker = Arc::new(Broker {
            prompter,
            sessions: Mutex::new(HashMap::new()),
        });
        let router = Router::new()
            .route("/{session}", post(answer_prompt))
            .layer(DefaultBodyLimit::max(8192))
            .with_state(Arc::clone(&broker));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            broker,
            server,
            directory,
            socket,
        })
    }

    pub(crate) fn configure(&self, command: &mut Command, target: SshTarget) -> Registration {
        let id = Uuid::new_v4().to_string();
        let (closed, receiver) = watch::channel(());
        let cancelled = Arc::new(AtomicBool::new(false));
        self.broker.sessions.lock().insert(
            id.clone(),
            Session {
                target,
                cancelled: Arc::clone(&cancelled),
                closed: receiver,
            },
        );
        command
            .env("SSH_ASKPASS_REQUIRE", "force")
            .env("SSH_ASKPASS", self.directory.path().join("p"))
            .env("KINGSCODE_ASKPASS_SOCKET", &self.socket)
            .env("KINGSCODE_ASKPASS_SESSION", &id);
        if std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", ":0");
        }
        Registration {
            id,
            cancelled,
            broker: Arc::clone(&self.broker),
            _closed: closed,
        }
    }
}

impl Drop for Askpass {
    fn drop(&mut self) {
        self.server.abort();
    }
}

pub(crate) struct Registration {
    id: String,
    cancelled: Arc<AtomicBool>,
    broker: Arc<Broker>,
    _closed: watch::Sender<()>,
}

impl Registration {
    pub(crate) fn was_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.broker.sessions.lock().remove(&self.id);
    }
}

struct Settlement<'a> {
    prompter: &'a dyn PasswordPrompter,
    request_id: String,
}

impl Drop for Settlement<'_> {
    fn drop(&mut self) {
        self.prompter.settled(&self.request_id);
    }
}

async fn answer_prompt(
    State(broker): State<Arc<Broker>>,
    RoutePath(session): RoutePath<String>,
    prompt: String,
) -> Response {
    let Some((target, cancelled, mut closed)) = session_details(&broker, &session) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if cancelled.load(Ordering::Acquire) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if is_host_key_confirmation(&prompt) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let expires_at = match jiff::Timestamp::now().checked_add(PROMPT_TIMEOUT) {
        Ok(expires_at) => expires_at.to_string(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let destination = match &target.username {
        Some(username) => format!("{username}@{}", target.hostname),
        None => target.hostname,
    };
    let request_id = Uuid::new_v4().to_string();
    let settlement = Settlement {
        prompter: broker.prompter.as_ref(),
        request_id: request_id.clone(),
    };
    let request = PasswordPromptRequest {
        request_id,
        destination,
        username: target.username,
        prompt,
        expires_at,
    };
    let answer = tokio::select! {
        result = timeout(PROMPT_TIMEOUT, settlement.prompter.prompt(request)) => match result {
            Ok(secret) => secret,
            Err(_) => None,
        },
        _ = closed.changed() => return StatusCode::FORBIDDEN.into_response(),
    };
    match answer {
        Some(secret) if !secret.contains(['\0', '\r', '\n']) => {
            format!("{secret}\n").into_response()
        }
        _ => {
            cancelled.store(true, Ordering::Release);
            StatusCode::FORBIDDEN.into_response()
        }
    }
}

fn is_host_key_confirmation(prompt: &str) -> bool {
    let prompt = prompt.to_ascii_lowercase();
    prompt.contains("are you sure you want to continue connecting")
        || prompt.contains("authenticity of host")
}

fn session_details(
    broker: &Broker,
    id: &str,
) -> Option<(SshTarget, Arc<AtomicBool>, watch::Receiver<()>)> {
    broker.sessions.lock().get(id).map(|session| {
        (
            session.target.clone(),
            Arc::clone(&session.cancelled),
            session.closed.clone(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::is_host_key_confirmation;

    #[test]
    fn identifies_host_key_confirmation_prompts() {
        assert!(is_host_key_confirmation(
            "Are you sure you want to continue connecting (yes/no/[fingerprint])?"
        ));
        assert!(is_host_key_confirmation(
            "The authenticity of host 'server' can't be established."
        ));
        assert!(!is_host_key_confirmation(
            "alice@server.example's password:"
        ));
    }
}
