//! Exercises provisioning and tunnel recovery through a real loopback OpenSSH server.

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[test]
fn provisions_and_recovers_a_tunnel() {
    eprintln!("skipping sshd integration test: the SSH installer requires macOS or Linux");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod openssh {
    use std::collections::VecDeque;
    use std::ffi::OsStr;
    use std::fmt::Debug;
    use std::fs::{self, File};
    use std::future::{Future, ready};
    use std::net::{Ipv6Addr, SocketAddr};
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::pin::Pin;
    use std::process::{Child, Command, Output, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    use kingscode_ssh::{
        EnsureOptions, EnsureOutcome, PasswordPromptRequest, PasswordPrompter, RemoteServerKind,
        SshBootstrap, SshError, SshManager, SshManagerConfig, SshTarget, target_key,
    };
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::{Pid, geteuid};
    use parking_lot::Mutex;
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::time::{sleep, timeout};

    const HOST: &str = "127.0.0.1";
    const ALIAS: &str = "kingscode-sshd-test";
    const VERSION: &str = "9.9.9";
    const ENVIRONMENT_ID: &str = "69c0cdf4-4697-467c-8f14-61aeb6dc71f8";
    const DESCRIPTOR_PATH: &str = "/.well-known/t3/environment";
    const PAIR_CODE: &str = "fixture-pair-code";

    struct NoPassword;

    impl PasswordPrompter for NoPassword {
        fn prompt(
            &self,
            _request: PasswordPromptRequest,
        ) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> {
            Box::pin(ready(None))
        }

        fn settled(&self, _request_id: &str) {}
    }

    struct ScriptedPasswords {
        requests: Mutex<Vec<PasswordPromptRequest>>,
        answers: Mutex<VecDeque<Option<String>>>,
    }

    impl PasswordPrompter for ScriptedPasswords {
        fn prompt(
            &self,
            request: PasswordPromptRequest,
        ) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> {
            self.requests.lock().push(request);
            Box::pin(ready(self.answers.lock().pop_front().flatten()))
        }

        fn settled(&self, _request_id: &str) {}
    }

    struct Sshd {
        child: Child,
        ssh_program: PathBuf,
        ssh_config: PathBuf,
        control_dir: PathBuf,
        target: SshTarget,
    }

    impl Sshd {
        fn ssh(&self) -> Command {
            let mut command = Command::new(&self.ssh_program);
            command.arg("-F").arg(&self.ssh_config);
            command
        }

        fn control_socket(&self) -> Option<PathBuf> {
            let digest = Sha256::digest(target_key(&self.target).as_bytes());
            let short_hash: String = digest
                .iter()
                .take(8)
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let entries = match fs::read_dir(&self.control_dir) {
                Ok(entries) => entries,
                Err(_) => return None,
            };
            entries.filter_map(Result::ok).find_map(|entry| {
                let path = entry.path();
                let has_control_name = path.extension() == Some(OsStr::new("sock"))
                    || entry.file_name() == OsStr::new(&short_hash);
                if has_control_name && entry.file_type().is_ok_and(|kind| kind.is_socket()) {
                    Some(path)
                } else {
                    None
                }
            })
        }

        fn exit_master(&self, socket: &Path) -> Command {
            let mut command = self.ssh();
            command.arg("-S").arg(socket).args(["-O", "exit", ALIAS]);
            command
        }
    }

    impl Drop for Sshd {
        fn drop(&mut self) {
            if let Some(socket) = self.control_socket() {
                let _ = self.exit_master(&socket).output();
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn require_ok<T, E: Debug>(result: Result<T, E>, action: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{action}: {error:?}"),
        }
    }

    fn run_command(command: &mut Command, action: &str) -> Output {
        let output = require_ok(command.output(), action);
        assert!(
            output.status.success(),
            "{action}: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
        output
    }

    fn find_program(name: &str) -> Option<PathBuf> {
        let search_path = match std::env::var_os("PATH") {
            Some(path) => path,
            None => Default::default(),
        };
        std::env::split_paths(&search_path)
            .chain([PathBuf::from("/usr/sbin"), PathBuf::from("/usr/bin")])
            .map(|dir| dir.join(name))
            .find_map(|path| {
                let metadata = fs::metadata(&path).ok();
                if metadata
                    .is_some_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
                {
                    std::path::absolute(path).ok()
                } else {
                    None
                }
            })
    }

    async fn start_sshd(root: &Path, sshd: &Path, keygen: &Path, ssh: PathBuf) -> Sshd {
        let host_key = root.join("host_key");
        let client_key = root.join("client_key");
        for key in [&host_key, &client_key] {
            run_command(
                Command::new(keygen)
                    .args(["-q", "-t", "ed25519", "-N", "", "-f"])
                    .arg(key),
                "generate temporary SSH key",
            );
        }
        let user = run_command(Command::new("id").arg("-un"), "find current username");
        let user = require_ok(String::from_utf8(user.stdout), "decode current username");
        let username = user.trim();
        let port_reservation =
            require_ok(std::net::TcpListener::bind((HOST, 0)), "reserve sshd port");
        let address = require_ok(port_reservation.local_addr(), "read sshd address");
        let port = address.port();

        let authorized_keys = root.join("authorized_keys");
        let known_hosts = root.join("known_hosts");
        let server_config = root.join("sshd_config");
        let ssh_config = root.join("ssh_config");
        let server_log = root.join("sshd.log");
        require_ok(
            fs::copy(root.join("client_key.pub"), &authorized_keys),
            "authorize client key",
        );
        let public_host_key = require_ok(
            fs::read_to_string(root.join("host_key.pub")),
            "read public host key",
        );
        require_ok(
            fs::write(&known_hosts, format!("[{HOST}]:{port} {public_host_key}")),
            "write known hosts",
        );
        // The private fixture directory is under /tmp, outside the account's home.
        require_ok(
            fs::write(
                &server_config,
                format!(
                    "ListenAddress {HOST}\nPort {port}\nHostKey {}\nPidFile {}\n\
                     AuthorizedKeysFile {}\nStrictModes no\nAllowUsers {username}\n\
                     AuthenticationMethods publickey\nPasswordAuthentication no\n\
                     KbdInteractiveAuthentication no\nUsePAM no\nPermitUserRC no\nLogLevel VERBOSE\n",
                    host_key.display(),
                    root.join("sshd.pid").display(),
                    authorized_keys.display(),
                ),
            ),
            "write sshd configuration",
        );
        require_ok(
            fs::write(
                &ssh_config,
                format!(
                    "Host {ALIAS} {HOST}\n  HostName {HOST}\n  Port {port}\n  User {username}\n\
                     IdentityFile {}\n  IdentitiesOnly yes\n  IdentityAgent none\n\
                     UserKnownHostsFile {}\n  GlobalKnownHostsFile /dev/null\n\
                     StrictHostKeyChecking yes\n  ConnectTimeout 3\n",
                    client_key.display(),
                    known_hosts.display(),
                ),
            ),
            "write SSH client configuration",
        );

        let log = require_ok(File::create(&server_log), "open sshd log");
        drop(port_reservation);
        let child = require_ok(
            Command::new(sshd)
                .args(["-D", "-e", "-f"])
                .arg(&server_config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn(),
            "start unprivileged sshd",
        );
        let mut fixture = Sshd {
            child,
            ssh_program: ssh,
            ssh_config,
            control_dir: root.join("control"),
            target: SshTarget {
                alias: ALIAS.to_string(),
                hostname: HOST.to_string(),
                username: Some(username.to_string()),
                port: Some(port),
            },
        };
        let ready = timeout(Duration::from_secs(5), async {
            while TcpStream::connect(address).await.is_err() {
                if require_ok(fixture.child.try_wait(), "check sshd process").is_some() {
                    return false;
                }
                sleep(Duration::from_millis(25)).await;
            }
            true
        });
        assert!(
            ready.await.is_ok_and(|ready| ready),
            "sshd did not listen on {address}: {:?}",
            fs::read_to_string(server_log),
        );
        run_command(
            fixture.ssh().args(["-oBatchMode=yes", ALIAS, "true"]),
            "authenticate to fixture sshd",
        );
        fixture
    }

    fn package_release(root: &Path) -> PathBuf {
        let release = root.join("release");
        let payload = root.join("payload");
        let cli = payload.join("bin/kingscode");
        let web = payload.join("share/kingscode/web");
        require_ok(fs::create_dir(&release), "create release directory");
        require_ok(
            fs::create_dir_all(payload.join("bin")),
            "create package bin directory",
        );
        require_ok(fs::create_dir_all(&web), "create package web directory");
        require_ok(
            fs::write(&cli, include_bytes!("fixtures/sshd/kingscode.sh")),
            "stage KingsCode stub",
        );
        require_ok(
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)),
            "make stub executable",
        );
        require_ok(
            fs::write(
                web.join("index.html"),
                "<!doctype html><title>Fixture</title>\n",
            ),
            "stage required web index",
        );
        let archive = root.join("payload.tar.gz");
        run_command(
            Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(root)
                .arg("payload"),
            "package stub release",
        );
        let bytes = require_ok(fs::read(&archive), "read release archive for checksum");
        let digest = Sha256::digest(bytes);
        let platform = std::env::consts::OS;
        let mut checksums = String::new();
        // The POSIX stub runs on either architecture, including a native shell under Rosetta.
        for arch in ["x64", "arm64"] {
            let name = format!("kingscode-daemon-{VERSION}-{platform}-{arch}.tar.gz");
            require_ok(
                fs::hard_link(&archive, release.join(&name)),
                "stage release archive",
            );
            checksums.push_str(&format!("{digest:x}  {name}\n"));
        }
        require_ok(
            fs::write(release.join("SHA256SUMS.txt"), checksums),
            "write release checksums",
        );
        release
    }

    fn fixture_config(
        root: &Path,
        release: &Path,
        ssh_program: PathBuf,
        ssh_config: PathBuf,
        remote_port: u16,
    ) -> SshManagerConfig {
        let remote_env = [
            ("HOME", root.join("home").display().to_string()),
            ("PATH", "/usr/bin:/bin:/usr/sbin:/sbin".to_string()),
            (
                "KINGSCODE_INSTALL_DIR",
                root.join("install").display().to_string(),
            ),
            ("KINGSCODE_BIN_DIR", root.join("bin").display().to_string()),
            (
                "KINGSCODE_DATA_DIR",
                root.join("data").display().to_string(),
            ),
            (
                "KINGSCODE_SSH_BIN",
                root.join("bin/kingscode").display().to_string(),
            ),
            ("KINGSCODE_TEST_VERSION", VERSION.to_string()),
            ("KINGSCODE_TEST_ENVIRONMENT_ID", ENVIRONMENT_ID.to_string()),
            ("KINGSCODE_TEST_PORT", remote_port.to_string()),
        ];
        SshManagerConfig {
            ssh_program,
            control_dir: root.join("control"),
            app_version: VERSION.to_string(),
            asset_base_url: Some(format!("file://{}", release.display())),
            local_hostname: ALIAS.to_string(),
            ssh_config_file: Some(ssh_config),
            remote_env: remote_env
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect(),
        }
    }

    async fn serve_descriptor(listener: TcpListener, starts: PathBuf) {
        let body =
            json!({ "environmentId": ENVIRONMENT_ID, "label": ALIAS, "serverVersion": VERSION });
        while let Ok((stream, _)) = listener.accept().await {
            let _ = timeout(Duration::from_secs(2), async {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                if !matches!(stream.read_line(&mut line).await, Ok(count) if count > 0) {
                    return;
                }
                let wanted_path = line.split_whitespace().take(2).eq(["GET", DESCRIPTOR_PATH]);
                loop {
                    line.clear();
                    if !matches!(stream.read_line(&mut line).await, Ok(count) if count > 0) {
                        return;
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let (status, payload) = if wanted_path && starts.is_file() {
                    ("200 OK", body.to_string())
                } else {
                    ("404 Not Found", "{}".to_string())
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len(),
                );
                let _ = stream.get_mut().write_all(response.as_bytes()).await;
            })
            .await;
        }
    }

    async fn ensure_ready(
        manager: &SshManager,
        target: &SshTarget,
        issue_pairing_token: bool,
    ) -> SshBootstrap {
        match require_ok(
            manager
                .ensure(
                    target,
                    EnsureOptions {
                        issue_pairing_token,
                    },
                )
                .await,
            "ensure SSH environment",
        ) {
            EnsureOutcome::Ready(bootstrap) => bootstrap,
            outcome => panic!("expected a ready SSH connection: {outcome:?}"),
        }
    }

    async fn assert_descriptor_through_forward(bootstrap: &SshBootstrap) -> SocketAddr {
        let address = match bootstrap.http_base_url.strip_prefix("http://") {
            Some(address) => require_ok(address.parse::<SocketAddr>(), "parse forwarded address"),
            None => panic!("expected a loopback HTTP URL: {}", bootstrap.http_base_url),
        };
        assert_eq!(address.ip().to_string(), HOST);
        assert_ne!(
            address.port(),
            bootstrap.remote_port,
            "HTTP URL must use the local forward"
        );
        let response = require_ok(
            timeout(Duration::from_secs(5), async {
                let mut stream = require_ok(
                    TcpStream::connect(address).await,
                    "connect to forwarded port",
                );
                let request = format!(
                    "GET {DESCRIPTOR_PATH} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
                );
                require_ok(
                    stream.write_all(request.as_bytes()).await,
                    "request environment descriptor",
                );
                let mut response = String::new();
                require_ok(
                    stream.read_to_string(&mut response).await,
                    "read environment descriptor response",
                );
                response
            })
            .await,
            "fetch descriptor through SSH forward before timeout",
        );
        assert!(
            response.starts_with("HTTP/1.1 200 OK\r\n"),
            "unexpected response: {response}"
        );
        let body = match response.split_once("\r\n\r\n") {
            Some((_, body)) => body,
            None => panic!("missing HTTP response body: {response}"),
        };
        let descriptor: Value = require_ok(
            serde_json::from_str(body),
            "parse environment descriptor JSON",
        );
        assert_eq!(
            descriptor.get("environmentId").and_then(Value::as_str),
            Some(ENVIRONMENT_ID)
        );
        address
    }

    async fn wait_for_forward_to_close(address: SocketAddr) {
        require_ok(
            timeout(Duration::from_secs(5), async {
                while TcpStream::connect(address).await.is_ok() {
                    sleep(Duration::from_millis(25)).await;
                }
            })
            .await,
            "wait for the SSH forward to close",
        );
    }

    async fn assert_preview_echo(port: u16) {
        require_ok(
            timeout(Duration::from_secs(5), async {
                let mut stream = require_ok(
                    TcpStream::connect((HOST, port)).await,
                    "connect through the SSH preview forward",
                );
                let payload = b"\0\xffpreview";
                require_ok(stream.write_all(payload).await, "send preview bytes");
                let mut echoed = [0; 9];
                require_ok(stream.read_exact(&mut echoed).await, "read preview echo");
                assert_eq!(&echoed, payload);
            })
            .await,
            "round-trip bytes through the SSH preview forward",
        );
    }

    fn assert_daemon_running(starts: &Path, runs_as_other_user: bool) -> Pid {
        let launches = require_ok(fs::read_to_string(starts), "read daemon start markers");
        assert_eq!(
            launches.lines().count(),
            1,
            "daemon was started more than once: {launches}"
        );
        let pid = Pid::from_raw(require_ok(launches.trim().parse(), "parse stub daemon PID"));
        assert!(pid.as_raw() > 0, "invalid daemon PID: {pid}");
        let liveness = kill(pid, None);
        if !(runs_as_other_user && liveness == Err(Errno::EPERM)) {
            require_ok(liveness, "check that the stub daemon is still running");
        }
        pid
    }

    /// Skips locally, but fails in CI (GitHub Actions sets `CI`), where a skip would let the job
    /// pass without exercising SSH at all.
    fn skip_unless_ci(reason: &str) {
        if std::env::var_os("CI").is_some() {
            panic!("sshd integration test cannot run in CI: {reason}");
        }
        eprintln!("skipping sshd integration test: {reason}");
    }

    #[tokio::test]
    async fn provisions_and_recovers_a_tunnel() {
        let Some(sshd) = find_program("sshd") else {
            skip_unless_ci("sshd not found");
            return;
        };
        let Some(keygen) = find_program("ssh-keygen") else {
            skip_unless_ci("ssh-keygen not found");
            return;
        };
        let Some(ssh) = find_program("ssh") else {
            skip_unless_ci("ssh not found");
            return;
        };
        if geteuid().is_root() {
            skip_unless_ci("run as a non-root user to exercise unprivileged sshd");
            return;
        }

        // OpenSSH appends a temporary suffix to ControlPath before binding its Unix socket.
        let temp = require_ok(
            tempfile::Builder::new()
                .prefix("kc-sshd-")
                .tempdir_in("/tmp"),
            "create short SSH fixture directory",
        );
        let root = temp.path();
        let fixture = start_sshd(root, &sshd, &keygen, ssh).await;
        let release = package_release(root);
        let install = root.join("install");
        let bin = root.join("bin");
        let data = root.join("data");
        let cli = bin.join("kingscode");
        let starts = data.join("starts");
        let commands = data.join("commands");
        require_ok(fs::create_dir(&data), "create remote data directory");
        require_ok(
            fs::create_dir(root.join("home")),
            "create isolated bootstrap home",
        );
        let listener = require_ok(
            TcpListener::bind((HOST, 0)).await,
            "bind stub daemon listener",
        );
        let remote_port = require_ok(listener.local_addr(), "read stub daemon address").port();
        let daemon_http = tokio::spawn(serve_descriptor(listener, starts.clone()));
        let echo = require_ok(
            TcpListener::bind((HOST, 0)).await,
            "bind preview echo listener",
        );
        let preview_port = require_ok(echo.local_addr(), "read preview echo address").port();
        let preview_echo = tokio::spawn(async move {
            while let Ok((mut socket, _)) = echo.accept().await {
                let (mut reader, mut writer) = socket.split();
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
            }
        });
        let ipv6_preview = require_ok(
            TcpListener::bind((Ipv6Addr::LOCALHOST, preview_port)).await,
            "bind IPv6 preview listener on the same port",
        );
        let manager = SshManager::new(
            fixture_config(
                root,
                &release,
                fixture.ssh_program.clone(),
                fixture.ssh_config.clone(),
                remote_port,
            ),
            Arc::new(NoPassword),
        );

        assert!(!cli.exists());
        assert!(!starts.exists());
        assert!(matches!(
            manager
                .open_preview_forward(&fixture.target, preview_port)
                .await,
            Err(SshError::PreviewMasterUnavailable)
        ));
        let first = ensure_ready(&manager, &fixture.target, true).await;
        assert_eq!(first.target, fixture.target);
        assert_eq!(first.remote_port, remote_port);
        assert_eq!(first.remote_server_kind, RemoteServerKind::Managed);
        assert_eq!(first.pairing_token.as_deref(), Some(PAIR_CODE));
        assert!(cli.is_file(), "the release CLI was not installed");
        assert!(
            install
                .join("current/share/kingscode/web/index.html")
                .is_file()
        );
        let first_address = assert_descriptor_through_forward(&first).await;
        assert_eq!(first.ws_base_url, format!("ws://{first_address}/ws"));
        let original_pid = assert_daemon_running(&starts, false);
        let before_reuse = require_ok(
            fs::read_to_string(&commands),
            "read CLI invocations before reuse",
        );

        let reused = ensure_ready(&manager, &fixture.target, false).await;
        assert_eq!(reused.http_base_url, first.http_base_url);
        assert_eq!(reused.ws_base_url, first.ws_base_url);
        assert_eq!(reused.remote_port, remote_port);
        assert_eq!(reused.remote_server_kind, first.remote_server_kind);
        assert_eq!(reused.pairing_token, None);
        assert_eq!(
            require_ok(
                fs::read_to_string(&commands),
                "read CLI invocations after reuse"
            ),
            before_reuse
        );

        assert!(matches!(
            manager.open_preview_forward(&fixture.target, 0).await,
            Err(SshError::InvalidPreviewPort)
        ));
        let local_preview = require_ok(
            manager
                .open_preview_forward(&fixture.target, preview_port)
                .await,
            "open SSH preview forward",
        );
        assert_preview_echo(local_preview).await;
        assert_eq!(
            require_ok(
                manager
                    .open_preview_forward(&fixture.target, preview_port)
                    .await,
                "reuse SSH preview forward",
            ),
            local_preview
        );
        assert!(matches!(
            manager
                .open_preview_forward_at(&fixture.target, preview_port, Some("example.test"))
                .await,
            Err(SshError::InvalidPreviewHost)
        ));
        let ipv6_local_port = require_ok(
            manager
                .open_preview_forward_at(&fixture.target, preview_port, Some("[::1]"))
                .await,
            "open SSH IPv6 preview forward",
        );
        assert_ne!(ipv6_local_port, local_preview);
        let ipv6_client = require_ok(
            TcpStream::connect((HOST, ipv6_local_port)).await,
            "connect through the IPv6 preview forward",
        );
        let (ipv6_server, _) = require_ok(
            require_ok(
                timeout(Duration::from_secs(5), ipv6_preview.accept()).await,
                "wait for the IPv6 preview listener",
            ),
            "accept an IPv6 preview connection",
        );
        drop((ipv6_server, ipv6_client));
        require_ok(
            manager
                .close_preview_forward(&fixture.target, ipv6_local_port)
                .await,
            "close only the IPv6 preview forward",
        );
        assert_preview_echo(local_preview).await;
        for _ in 0..2 {
            require_ok(
                manager
                    .close_preview_forward(&fixture.target, local_preview)
                    .await,
                "close SSH preview forward",
            );
        }
        wait_for_forward_to_close(SocketAddr::from(([127, 0, 0, 1], local_preview))).await;
        let old_preview = require_ok(
            manager
                .open_preview_forward(&fixture.target, preview_port)
                .await,
            "reopen SSH preview forward",
        );

        let socket = match fixture.control_socket() {
            Some(socket) => socket,
            None => panic!(
                "missing OpenSSH control socket in {}",
                fixture.control_dir.display()
            ),
        };
        run_command(
            &mut fixture.exit_master(&socket),
            "force OpenSSH control master to exit",
        );
        wait_for_forward_to_close(first_address).await;
        wait_for_forward_to_close(SocketAddr::from(([127, 0, 0, 1], old_preview))).await;
        let reconnected = ensure_ready(&manager, &fixture.target, true).await;
        assert_eq!(reconnected.remote_port, remote_port);
        assert_eq!(reconnected.remote_server_kind, RemoteServerKind::External);
        assert_eq!(reconnected.remote_server_kind, RemoteServerKind::External);
        assert_eq!(reconnected.pairing_token.as_deref(), Some(PAIR_CODE));
        let new_address = assert_descriptor_through_forward(&reconnected).await;
        assert_eq!(assert_daemon_running(&starts, false), original_pid);
        let new_preview = require_ok(
            manager
                .open_preview_forward(&fixture.target, preview_port)
                .await,
            "open SSH preview forward after reconnecting",
        );
        assert_preview_echo(new_preview).await;

        require_ok(
            manager.disconnect(&fixture.target).await,
            "disconnect SSH environment",
        );
        wait_for_forward_to_close(new_address).await;
        wait_for_forward_to_close(SocketAddr::from(([127, 0, 0, 1], new_preview))).await;
        assert_eq!(assert_daemon_running(&starts, false), original_pid);
        require_ok(
            fs::write(&cli, "#!/bin/sh\nexit 1\n"),
            "simulate a broken remote CLI",
        );
        assert!(
            manager
                .ensure(&fixture.target, EnsureOptions::default())
                .await
                .is_err()
        );
        assert!(
            fixture.control_socket().is_none(),
            "failed provisioning left a persistent master"
        );
        manager.shutdown().await;
        daemon_http.abort();
        preview_echo.abort();
    }

    #[tokio::test]
    async fn logs_in_with_a_password() {
        if !cfg!(target_os = "linux") || std::env::var_os("CI").is_none() {
            eprintln!("skipping password SSH integration test: requires the Linux CI fixture");
            return;
        }
        let (Ok(username), Ok(password), Ok(port), Some(known_hosts)) = (
            std::env::var("KC_SSH_PASSWORD_USER"),
            std::env::var("KC_SSH_PASSWORD"),
            std::env::var("KC_SSH_PASSWORD_PORT"),
            std::env::var_os("KC_SSH_PASSWORD_KNOWN_HOSTS"),
        ) else {
            skip_unless_ci("password fixture environment is incomplete");
            return;
        };
        assert!(!password.is_empty(), "password fixture credential is empty");
        let port = require_ok(port.parse::<u16>(), "parse password fixture SSH port");
        let Some(ssh) = find_program("ssh") else {
            skip_unless_ci("ssh not found");
            return;
        };

        let temp = require_ok(
            tempfile::Builder::new()
                .prefix("kc-pass-")
                .tempdir_in("/tmp"),
            "create short password SSH fixture directory",
        );
        let root = temp.path();
        let release = package_release(root);
        for dir in [root, release.as_path()] {
            require_ok(
                fs::set_permissions(dir, fs::Permissions::from_mode(0o755)),
                "make password fixture files accessible to the SSH user",
            );
        }
        for name in ["home", "install", "bin", "data"] {
            let dir = root.join(name);
            require_ok(fs::create_dir(&dir), "create shared fixture directory");
            require_ok(
                fs::set_permissions(dir, fs::Permissions::from_mode(0o777)),
                "allow the SSH user to write fixture files",
            );
        }
        let ssh_config = root.join("ssh_config");
        require_ok(
            fs::write(
                &ssh_config,
                format!(
                    "Host {ALIAS}\n  HostName {HOST}\n  Port {port}\n  User {username}\n\
                     PubkeyAuthentication no\n  IdentityAgent none\n\
                     PreferredAuthentications password\n  StrictHostKeyChecking yes\n\
                     UserKnownHostsFile \"{}\"\n  GlobalKnownHostsFile /dev/null\n",
                    Path::new(&known_hosts).display(),
                ),
            ),
            "write password SSH client configuration",
        );
        let target = SshTarget {
            alias: ALIAS.to_string(),
            hostname: HOST.to_string(),
            username: Some(username.clone()),
            port: Some(port),
        };
        let starts = root.join("data/starts");
        let listener = require_ok(
            TcpListener::bind((HOST, 0)).await,
            "bind stub daemon listener",
        );
        let remote_port = require_ok(listener.local_addr(), "read stub daemon address").port();
        let daemon_http = tokio::spawn(serve_descriptor(listener, starts.clone()));
        let prompter = Arc::new(ScriptedPasswords {
            requests: Mutex::new(Vec::new()),
            answers: Mutex::new(VecDeque::from([
                None,
                Some(format!("{password}x")),
                Some(password.clone()),
                Some(password),
            ])),
        });
        let manager = SshManager::new(
            fixture_config(root, &release, ssh, ssh_config, remote_port),
            prompter.clone(),
        );

        assert!(matches!(
            require_ok(
                manager.ensure(&target, EnsureOptions::default()).await,
                "cancel password authentication",
            ),
            EnsureOutcome::PromptCancelled { .. }
        ));
        assert_eq!(prompter.requests.lock().len(), 1);
        assert!(!starts.exists(), "daemon started after prompt cancellation");

        let first = ensure_ready(&manager, &target, false).await;
        assert_eq!(
            prompter.requests.lock().len(),
            3,
            "expected two login prompts"
        );
        assert_eq!(first.remote_server_kind, RemoteServerKind::Managed);
        let first_address = assert_descriptor_through_forward(&first).await;
        let original_pid = assert_daemon_running(&starts, true);

        let reused = ensure_ready(&manager, &target, false).await;
        assert_eq!(
            prompter.requests.lock().len(),
            3,
            "master reuse prompted again"
        );
        assert_eq!(reused.http_base_url, first.http_base_url);

        require_ok(
            manager.disconnect(&target).await,
            "disconnect SSH environment",
        );
        wait_for_forward_to_close(first_address).await;
        let reconnected = ensure_ready(&manager, &target, false).await;
        assert_eq!(
            prompter.requests.lock().len(),
            4,
            "expected one reconnect prompt"
        );
        assert_descriptor_through_forward(&reconnected).await;
        assert_eq!(assert_daemon_running(&starts, true), original_pid);

        let destination = format!("{username}@{HOST}");
        for request in prompter.requests.lock().iter() {
            assert_eq!(request.username.as_deref(), Some(username.as_str()));
            assert_eq!(request.destination, destination);
            assert!(!request.prompt.trim().is_empty());
        }
        manager.shutdown().await;
        daemon_http.abort();
        require_ok(
            fs::remove_dir_all(root.join("data")),
            "stop the stub daemon",
        );
    }
}
