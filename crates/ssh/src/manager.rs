//! Per-target OpenSSH control masters and validated loopback forwards.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::{Mutex, OnceCell, RwLock};
use tokio::time::{sleep, timeout};

use crate::askpass::Askpass;
use crate::bootstrap;
use crate::discovery::{
    parse_resolved_host, resolve_config, should_accept_new_host_key, validate_alias,
};
use crate::process::{COMMAND_TIMEOUT, checked, io_error, run};
use crate::{
    EnsureOptions, EnsureOutcome, PasswordPrompter, RemoteServerKind, SshBootstrap, SshError,
    SshManagerConfig, SshTarget, target_key,
};

#[derive(Clone, Copy)]
struct Forward {
    local_port: u16,
    remote_addr: SocketAddr,
}

impl Forward {
    fn specification(self) -> String {
        format!("127.0.0.1:{}:{}", self.local_port, self.remote_addr)
    }
}

#[derive(Clone, Copy)]
struct PreviewForward {
    forward: Forward,
    confirmed: bool,
}

struct Connection {
    target: SshTarget,
    socket: PathBuf,
    daemon_forward: Option<(Forward, RemoteServerKind)>,
    preview_forwards: HashMap<SocketAddr, PreviewForward>,
}

type Connections = HashMap<String, Arc<Mutex<Connection>>>;

/// Manages independent SSH control masters and loopback tunnels.
pub struct SshManager {
    pub(crate) config: SshManagerConfig,
    prompter: Arc<dyn PasswordPrompter>,
    askpass: OnceCell<Askpass>,
    connections: Mutex<Connections>,
    lifecycle: RwLock<()>,
    health_client: OnceCell<reqwest::Client>,
}

impl SshManager {
    /// Creates a manager. The control directory and prompt broker are opened on demand.
    pub fn new(config: SshManagerConfig, prompter: Arc<dyn PasswordPrompter>) -> Self {
        Self {
            config,
            prompter,
            askpass: OnceCell::new(),
            connections: Mutex::new(HashMap::new()),
            lifecycle: RwLock::new(()),
            health_client: OnceCell::new(),
        }
    }

    /// Establishes or repairs a tunnel, leaving a running remote daemon in place.
    pub async fn ensure(
        &self,
        target: &SshTarget,
        options: EnsureOptions,
    ) -> Result<EnsureOutcome, SshError> {
        if let Err(error) = validate_alias(&target.alias) {
            return Err(error);
        }
        if let Some(username) = &target.username
            && (username.is_empty()
                || !username.chars().all(|character| {
                    character.is_alphanumeric() || matches!(character, '.' | '_' | '-' | '@' | '+')
                }))
        {
            return Err(SshError::InvalidAlias);
        }
        let key = target_key(target);
        let socket = match control_socket(&self.config.control_dir, &key) {
            Ok(socket) => socket,
            Err(error) => return Err(error),
        };
        let _lifecycle = self.lifecycle.read().await;
        let connection = self
            .connections
            .lock()
            .await
            .entry(key)
            .or_insert_with(|| {
                Arc::new(Mutex::new(Connection {
                    target: target.clone(),
                    socket,
                    daemon_forward: None,
                    preview_forwards: HashMap::new(),
                }))
            })
            .clone();
        let mut connection = connection.lock().await;
        if let Err(error) = prepare_directory(&self.config.control_dir) {
            return Err(error);
        }

        let mut master_alive = self.control(&connection, "check", None).await.is_ok();
        if master_alive && let Some((forward, kind)) = connection.daemon_forward {
            if self.forward_healthy(forward).await {
                return self.ready(&connection, forward, kind, options).await;
            }
            // An idle master can answer -O check before TCP notices a lost connection.
            // Replace it once a previously established forward stops answering.
            if let Err(error) = self.close(&mut connection).await {
                return Err(error);
            }
            master_alive = false;
        }
        if !master_alive {
            if let Err(error) = prune_stale_socket(&connection.socket).await {
                return Err(error);
            }
            // Preview listeners belong to the old master. Callers can open new
            // forwards after reconnecting and receive their new local ports.
            connection.daemon_forward = None;
            connection.preview_forwards.clear();
            match self.start_master(&connection).await {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(EnsureOutcome::PromptCancelled {
                        message:
                            "SSH authentication was cancelled or the password prompt timed out."
                                .into(),
                    });
                }
                Err(error) => return Err(error),
            }
        }

        let result = self.provision_forward(&mut connection, options).await;
        if result.is_err() {
            // A failed first connection has no caller to disconnect its persistent master.
            let _ = self.close(&mut connection).await;
        }
        result
    }

    async fn provision_forward(
        &self,
        connection: &mut Connection,
        options: EnsureOptions,
    ) -> Result<EnsureOutcome, SshError> {
        let (remote_port, kind) =
            match bootstrap::ensure_daemon(self, &connection.target, &connection.socket).await {
                Ok(server) => server,
                Err(error) => return Err(error),
            };
        let remote_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, remote_port));
        let forward = match self.open_forward(connection, remote_addr, Some(kind)).await {
            Ok(forward) => forward,
            Err(error) => return Err(error),
        };
        if !self.forward_healthy(forward).await {
            return Err(SshError::Bootstrap(
                "The SSH tunnel could not reach the KingsCode environment endpoint.".into(),
            ));
        }
        self.ready(connection, forward, kind, options).await
    }

    /// Opens or reuses a preview forward on the target's existing control master.
    /// Preview forwards disappear when the master is replaced.
    pub async fn open_preview_forward(
        &self,
        target: &SshTarget,
        remote_port: u16,
    ) -> Result<u16, SshError> {
        self.open_preview_forward_at(target, remote_port, None)
            .await
    }

    /// Opens a preview forward for the selected remote loopback host and port.
    pub async fn open_preview_forward_at(
        &self,
        target: &SshTarget,
        remote_port: u16,
        remote_host: Option<&str>,
    ) -> Result<u16, SshError> {
        if remote_port == 0 {
            return Err(SshError::InvalidPreviewPort);
        }
        let remote_addr = match remote_host {
            None | Some("localhost" | "127.0.0.1") => {
                SocketAddr::from((Ipv4Addr::LOCALHOST, remote_port))
            }
            Some("[::1]" | "::1") => SocketAddr::from((Ipv6Addr::LOCALHOST, remote_port)),
            Some(_) => return Err(SshError::InvalidPreviewHost),
        };
        let _lifecycle = self.lifecycle.read().await;
        let connection = self
            .connections
            .lock()
            .await
            .get(&target_key(target))
            .cloned();
        let Some(connection) = connection else {
            return Err(SshError::PreviewMasterUnavailable);
        };
        let mut connection = connection.lock().await;
        if self.control(&connection, "check", None).await.is_err() {
            return Err(SshError::PreviewMasterUnavailable);
        }
        if let Some(preview) = connection.preview_forwards.get(&remote_addr).copied() {
            if preview.confirmed {
                return Ok(preview.forward.local_port);
            }
            // A dropped request may have reached the master without receiving a reply.
            let _ = self
                .control(&connection, "cancel", Some(preview.forward))
                .await;
            connection.preview_forwards.remove(&remote_addr);
        }
        self.open_forward(&mut connection, remote_addr, None)
            .await
            .map(|forward| forward.local_port)
    }

    /// Cancels the target's preview forward at this local port, if present.
    pub async fn close_preview_forward(
        &self,
        target: &SshTarget,
        local_port: u16,
    ) -> Result<(), SshError> {
        let _lifecycle = self.lifecycle.read().await;
        let connection = self
            .connections
            .lock()
            .await
            .get(&target_key(target))
            .cloned();
        let Some(connection) = connection else {
            return Ok(());
        };
        let mut connection = connection.lock().await;
        let Some(preview) = connection
            .preview_forwards
            .values_mut()
            .find(|preview| preview.forward.local_port == local_port)
        else {
            return Ok(());
        };
        preview.confirmed = false;
        let forward = preview.forward;
        if let Err(error) = self.control(&connection, "cancel", Some(forward)).await
            && !matches!(
                timeout(COMMAND_TIMEOUT, UnixStream::connect(&connection.socket)).await,
                Ok(Err(socket_error)) if missing_socket(&socket_error)
            )
        {
            return Err(error);
        }
        connection.preview_forwards.remove(&forward.remote_addr);
        Ok(())
    }

    /// Cancels all forwards and closes the control master for this target.
    pub async fn disconnect(&self, target: &SshTarget) -> Result<(), SshError> {
        let _lifecycle = self.lifecycle.read().await;
        let key = target_key(target);
        let connection = self.connections.lock().await.get(&key).cloned();
        if let Some(connection) = connection {
            return self.close(&mut *connection.lock().await).await;
        }
        Ok(())
    }

    /// Closes all tracked SSH connections. Remote daemons continue running.
    pub async fn shutdown(&self) {
        let _lifecycle = self.lifecycle.write().await;
        for connection in self.connections.lock().await.values() {
            let _ = self.close(&mut *connection.lock().await).await;
        }
    }

    fn ssh(&self, target: &SshTarget, socket: &Path) -> Command {
        let mut command = Command::new(&self.config.ssh_program);
        if let Some(config_file) = &self.config.ssh_config_file {
            command.arg("-F").arg(config_file);
        }
        // OpenSSH expands percent tokens in ControlPath.
        let socket = socket.as_os_str().as_encoded_bytes();
        let escaped = socket
            .iter()
            .copied()
            .flat_map(|byte| std::iter::once(byte).chain((byte == b'%').then_some(byte)))
            .collect::<Vec<_>>();
        command
            .arg("-S")
            .arg(std::ffi::OsStr::from_bytes(&escaped))
            .args(["-T", "-o", "RemoteCommand=none"]);
        if let Some(port) = target.port {
            command.arg("-p").arg(port.to_string());
        }
        if let Some(username) = &target.username {
            command.arg("-l").arg(username);
        }
        command
    }

    fn attach_command(&self, target: &SshTarget, socket: &Path) -> Command {
        let mut command = self.ssh(target, socket);
        // A lost master must not silently fall back to a separate interactive connection.
        command.args([
            "-o",
            "ControlMaster=no",
            "-o",
            "BatchMode=yes",
            "-o",
            "ProxyCommand=false",
        ]);
        command
    }

    pub(crate) async fn remote(
        &self,
        target: &SshTarget,
        socket: &Path,
        action: &'static str,
        remote_command: &str,
        input: Option<&[u8]>,
        duration: Duration,
    ) -> Result<Output, SshError> {
        let mut command = self.attach_command(target, socket);
        command.args([
            "-o",
            "SessionType=default",
            "--",
            &target.alias,
            remote_command,
        ]);
        match run(command, action, duration, input).await {
            Ok(output) => checked(output, action),
            Err(error) => Err(error),
        }
    }

    async fn control(
        &self,
        connection: &Connection,
        operation: &str,
        forward: Option<Forward>,
    ) -> Result<(), SshError> {
        const ACTION: &str = "control the SSH tunnel";
        let mut command = self.attach_command(&connection.target, &connection.socket);
        command.arg("-O").arg(operation);
        if let Some(forward) = forward {
            command.arg("-L").arg(forward.specification());
        }
        command.args(["--", &connection.target.alias]);
        match run(command, ACTION, COMMAND_TIMEOUT, None).await {
            Ok(output) => checked(output, ACTION).map(|_| ()),
            Err(error) => Err(error),
        }
    }

    async fn start_master(&self, connection: &Connection) -> Result<bool, SshError> {
        const ACTION: &str = "open the SSH connection";
        let askpass = match self
            .askpass
            .get_or_try_init(|| async {
                Askpass::start(&self.config.control_dir, Arc::clone(&self.prompter))
            })
            .await
        {
            Ok(askpass) => askpass,
            Err(error) => return Err(error),
        };
        let mut command = self.ssh(&connection.target, &connection.socket);
        let mut prompt_target = connection.target.clone();
        if let Ok(resolved_config) = resolve_config(
            &self.config.ssh_program,
            self.config.ssh_config_file.as_deref(),
            &connection.target.alias,
            connection.target.username.as_deref(),
            connection.target.port,
        )
        .await
        {
            if should_accept_new_host_key(&resolved_config) {
                command.args(["-o", "StrictHostKeyChecking=accept-new"]);
            }
            if prompt_target.username.is_none()
                && let Ok(resolved) = parse_resolved_host(&prompt_target.alias, &resolved_config)
            {
                prompt_target.username = resolved.username;
                prompt_target.hostname = resolved.hostname;
            }
        }
        let registration = askpass.configure(&mut command, prompt_target);
        // The post-authentication background process inherits stderr. A pipe would stay
        // open for the lifetime of the master, so capture startup diagnostics in a file.
        let diagnostics = match tempfile::tempfile_in(&self.config.control_dir) {
            Ok(file) => file,
            Err(error) => return Err(io_error(ACTION, error)),
        };
        let child_stderr = match diagnostics.try_clone() {
            Ok(file) => file,
            Err(error) => return Err(io_error(ACTION, error)),
        };
        command
            .args([
                "-M",
                "-o",
                "ControlMaster=yes",
                "-o",
                "ControlPersist=yes",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "ConnectTimeout=15",
                "-o",
                "BatchMode=no",
                "-o",
                "ClearAllForwardings=yes",
                "-N",
                "-f",
                "--",
                &connection.target.alias,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(child_stderr))
            .kill_on_drop(true);

        let status = timeout(Duration::from_secs(390), command.status()).await;
        if registration.was_cancelled() {
            if matches!(status, Ok(Ok(status)) if status.success()) {
                let _ = self.control(connection, "exit", None).await;
            }
            return Ok(false);
        }
        let status = match status {
            Ok(Ok(status)) => status,
            Ok(Err(error)) => return Err(io_error(ACTION, error)),
            Err(_) => return Err(SshError::Timeout(ACTION)),
        };
        let mut stderr = vec![0; 8192];
        match diagnostics.read_at(&mut stderr, 0) {
            Ok(read) => stderr.truncate(read),
            Err(_) => stderr.clear(),
        }
        let output = Output {
            status,
            stdout: Vec::new(),
            stderr,
        };
        if is_unknown_host_key_error(&output) {
            return Err(SshError::HostKeyNotKnown);
        }
        match checked(output, ACTION) {
            Ok(_) => self.control(connection, "check", None).await.map(|()| true),
            Err(error) => Err(error),
        }
    }

    async fn open_forward(
        &self,
        connection: &mut Connection,
        remote_addr: SocketAddr,
        daemon_kind: Option<RemoteServerKind>,
    ) -> Result<Forward, SshError> {
        const ACTION: &str = "select a local loopback port";
        // The bind and OpenSSH forward cannot reserve the same descriptor. Retry if
        // another process claims the port between closing the listener and forwarding.
        let mut last_error = SshError::Timeout("open an SSH port forward");
        for _ in 0..3 {
            let listener = match TcpListener::bind(("127.0.0.1", 0)) {
                Ok(listener) => listener,
                Err(error) => return Err(io_error(ACTION, error)),
            };
            let local_port = match listener.local_addr() {
                Ok(address) => address.port(),
                Err(error) => return Err(io_error(ACTION, error)),
            };
            let forward = Forward {
                local_port,
                remote_addr,
            };
            drop(listener);
            // Track the attempt before sending it so teardown can cancel it even
            // if the caller drops the future while the master processes it.
            if let Some(kind) = daemon_kind {
                connection.daemon_forward = Some((forward, kind));
            } else {
                connection.preview_forwards.insert(
                    remote_addr,
                    PreviewForward {
                        forward,
                        confirmed: false,
                    },
                );
            }
            match self.control(connection, "forward", Some(forward)).await {
                Ok(()) => {
                    if let Some(preview) = connection.preview_forwards.get_mut(&remote_addr)
                        && daemon_kind.is_none()
                    {
                        preview.confirmed = true;
                    }
                    return Ok(forward);
                }
                Err(error) => {
                    last_error = error;
                    let _ = self.control(connection, "cancel", Some(forward)).await;
                    if daemon_kind.is_some() {
                        connection.daemon_forward = None;
                    } else {
                        connection.preview_forwards.remove(&remote_addr);
                    }
                }
            }
        }
        Err(last_error)
    }

    async fn forward_healthy(&self, forward: Forward) -> bool {
        let Ok(client) = self
            .health_client
            .get_or_try_init(|| async {
                let _ = rustls::crypto::ring::default_provider().install_default();
                reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .timeout(Duration::from_secs(3))
                    .build()
            })
            .await
        else {
            return false;
        };
        let url = format!(
            "http://127.0.0.1:{}/.well-known/t3/environment",
            forward.local_port
        );
        let Ok(response) = client.get(url).send().await else {
            return false;
        };
        if !response.status().is_success() {
            return false;
        }
        let Ok(body) = response.bytes().await else {
            return false;
        };
        serde_json::from_slice::<serde_json::Value>(&body).is_ok_and(|json| {
            json.get("environmentId")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|id| !id.is_empty())
        })
    }

    async fn ready(
        &self,
        connection: &Connection,
        forward: Forward,
        kind: RemoteServerKind,
        options: EnsureOptions,
    ) -> Result<EnsureOutcome, SshError> {
        let pairing_token = if options.issue_pairing_token {
            match bootstrap::pair(
                self,
                &connection.target,
                &connection.socket,
                forward.remote_addr.port(),
            )
            .await
            {
                Ok(code) => Some(code),
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        Ok(EnsureOutcome::Ready(SshBootstrap {
            target: connection.target.clone(),
            http_base_url: format!("http://127.0.0.1:{}", forward.local_port),
            ws_base_url: format!("ws://127.0.0.1:{}/ws", forward.local_port),
            pairing_token,
            remote_port: forward.remote_addr.port(),
            remote_server_kind: kind,
        }))
    }

    async fn close(&self, connection: &mut Connection) -> Result<(), SshError> {
        let previews: Vec<_> = connection
            .preview_forwards
            .values_mut()
            .map(|preview| {
                preview.confirmed = false;
                preview.forward
            })
            .collect();
        for forward in previews {
            if self
                .control(connection, "cancel", Some(forward))
                .await
                .is_ok()
            {
                connection.preview_forwards.remove(&forward.remote_addr);
            }
        }
        if let Some((forward, _)) = connection.daemon_forward {
            let _ = self.control(connection, "cancel", Some(forward)).await;
        }
        let result = self.control(connection, "exit", None).await;
        // The master acknowledges exit before dropping its listener. Wait for the
        // listener to close before a queued ensure tries to create another one.
        let closed = timeout(Duration::from_secs(2), async {
            loop {
                match UnixStream::connect(&connection.socket).await {
                    Err(error) if missing_socket(&error) => return true,
                    Err(_) => return false,
                    Ok(_) if result.is_err() => return false,
                    Ok(_) => sleep(Duration::from_millis(25)).await,
                }
            }
        })
        .await;
        if matches!(closed, Ok(true)) {
            connection.daemon_forward = None;
            connection.preview_forwards.clear();
            return Ok(());
        }
        match result {
            Ok(()) => Err(SshError::Timeout("close the SSH control master")),
            Err(error) => Err(error),
        }
    }
}

fn is_unknown_host_key_error(output: &Output) -> bool {
    if output.status.success() {
        return false;
    }
    let diagnostic = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
    diagnostic.contains("host key is known") && diagnostic.contains("strict checking")
}

fn control_socket(directory: &Path, key: &str) -> Result<PathBuf, SshError> {
    use std::fmt::Write as _;

    let digest = Sha256::digest(key.as_bytes());
    let mut filename = String::with_capacity(21);
    for byte in digest.iter().take(8) {
        let _ = write!(filename, "{byte:02x}");
    }
    let socket = directory.join(format!("{filename}.sock"));
    // OpenSSH appends a dot and 16 temporary characters before binding ControlPath.
    if !directory.is_absolute()
        || socket.as_os_str().as_bytes().len() + 17 >= 104
        || directory
            .as_os_str()
            .as_bytes()
            .windows(2)
            .any(|bytes| bytes == b"${")
    {
        return Err(SshError::ControlDirectory(directory.to_path_buf()));
    }
    Ok(socket)
}

fn prepare_directory(directory: &Path) -> Result<(), SshError> {
    const ACTION: &str = "create the SSH control directory";
    if let Err(error) = std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(directory)
    {
        return Err(io_error(ACTION, error));
    }
    let metadata = match std::fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) => return Err(io_error(ACTION, error)),
    };
    if !metadata.is_dir()
        || metadata.uid() != nix::unistd::Uid::current().as_raw()
        || metadata.mode() & 0o777 != 0o700
    {
        return Err(SshError::ControlDirectory(directory.to_path_buf()));
    }
    Ok(())
}

fn missing_socket(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

async fn prune_stale_socket(socket: &Path) -> Result<(), SshError> {
    const ACTION: &str = "check the existing SSH control socket";
    match timeout(COMMAND_TIMEOUT, UnixStream::connect(socket)).await {
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            match std::fs::symlink_metadata(socket) {
                Ok(metadata) if metadata.file_type().is_socket() => {}
                Ok(_) => {
                    return Err(SshError::Bootstrap(
                        "The SSH control socket path is occupied by another file.".into(),
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(io_error(ACTION, error)),
            }
            match tokio::fs::remove_file(socket).await {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(io_error(ACTION, error)),
            }
        }
        Ok(Err(error)) => Err(io_error(ACTION, error)),
        Ok(Ok(_)) => Err(SshError::Bootstrap(
            "The existing SSH control master is unresponsive.".into(),
        )),
        Err(_) => Err(SshError::Timeout(ACTION)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PasswordPromptRequest;
    use parking_lot::Mutex as SyncMutex;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn recognizes_unknown_host_key_with_strict_checking() {
        let output = Output {
            status: std::process::ExitStatus::from_raw(255 << 8),
            stdout: Vec::new(),
            stderr: b"No ED25519 host key is known for server.example and you have requested strict checking.\n".to_vec(),
        };
        assert!(is_unknown_host_key_error(&output));

        let changed_key = Output {
            stderr: b"Host key verification failed.".to_vec(),
            ..output
        };
        assert!(!is_unknown_host_key_error(&changed_key));
    }

    #[test]
    fn keeps_socket_names_short_and_stable() {
        let directory = Path::new("/tmp/kingscode-ssh");
        let Ok(socket) = control_socket(directory, "example-key") else {
            panic!("expected a short socket path");
        };
        assert_eq!(socket.file_name().map(|name| name.len()), Some(21));
        assert!(socket.ends_with("c018c41c1afaf2c0.sock"));
        assert!(matches!(control_socket(directory, "example-key"), Ok(path) if path == socket));
        assert!(matches!(control_socket(directory, "other-key"), Ok(path) if path != socket));
        let long_directory = Path::new("/tmp").join("x".repeat(100));
        assert!(matches!(
            control_socket(&long_directory, "example-key"),
            Err(SshError::ControlDirectory(_))
        ));
    }

    #[derive(Default)]
    struct CancelPrompt {
        prompts: SyncMutex<Vec<PasswordPromptRequest>>,
        settled: SyncMutex<Vec<String>>,
    }

    impl PasswordPrompter for CancelPrompt {
        fn prompt(
            &self,
            request: PasswordPromptRequest,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<String>> + Send>> {
            self.prompts.lock().push(request);
            Box::pin(std::future::ready(None))
        }

        fn settled(&self, request_id: &str) {
            self.settled.lock().push(request_id.to_string());
        }
    }

    #[tokio::test]
    async fn cancelled_askpass_settles_and_returns_prompt_cancelled() {
        let mut curl = Command::new("curl");
        curl.arg("--version");
        if !run(curl, "locate curl", COMMAND_TIMEOUT, None)
            .await
            .is_ok_and(|output| output.status.success())
        {
            eprintln!("skipping SSH prompt test: curl not found");
            return;
        }
        let Ok(test_dir) = tempfile::Builder::new()
            .prefix("kc-ask-")
            .tempdir_in("/tmp")
        else {
            panic!("could not create the SSH prompt test directory");
        };
        let ssh_program = test_dir.path().join("ssh");
        assert!(
            std::fs::write(
                &ssh_program,
                concat!(
                    "#!/bin/sh\n",
                    "case \" $* \" in *' -O '*) exit 255 ;; esac\n",
                    "exec \"$SSH_ASKPASS\" '@fake prompt'\n",
                )
            )
            .is_ok()
        );
        assert!(
            std::fs::set_permissions(&ssh_program, std::fs::Permissions::from_mode(0o700)).is_ok()
        );

        let prompter = Arc::new(CancelPrompt::default());
        let manager = SshManager::new(
            SshManagerConfig {
                ssh_program,
                control_dir: test_dir.path().join("control"),
                app_version: "1.0.0".to_string(),
                asset_base_url: None,
                local_hostname: "desktop".to_string(),
                ssh_config_file: None,
                remote_env: Vec::new(),
            },
            prompter.clone(),
        );
        let target = SshTarget {
            alias: "test-server".to_string(),
            hostname: "server.example".to_string(),
            username: Some("alice".to_string()),
            port: Some(22),
        };
        let outcome = timeout(
            Duration::from_secs(10),
            manager.ensure(&target, EnsureOptions::default()),
        )
        .await;
        assert!(
            matches!(outcome, Ok(Ok(EnsureOutcome::PromptCancelled { .. }))),
            "{outcome:?}"
        );
        let prompts = prompter.prompts.lock();
        assert_eq!(prompts.len(), 1);
        let Some(request) = prompts.first() else {
            panic!("expected one prompt");
        };
        assert_eq!(request.destination, "alice@server.example");
        assert_eq!(request.prompt, "@fake prompt");
        assert!(request.expires_at.parse::<jiff::Timestamp>().is_ok());
        assert_eq!(
            prompter.settled.lock().as_slice(),
            [request.request_id.as_str()]
        );
    }
}
