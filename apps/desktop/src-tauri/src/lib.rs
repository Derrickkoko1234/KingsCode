mod app_nap;
mod editor;
mod local_fs;
mod navigation;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::Value;

use kingscode_daemon::{DaemonConfig, DaemonHandle};
use kingscode_protocol::DaemonBootstrap;
use serde::{Deserialize, Serialize};
use tauri::webview::NewWindowResponse;
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

#[cfg(target_os = "macos")]
use tauri::{
    TitleBarStyle,
    menu::{Menu, MenuBuilder, PredefinedMenuItem, SubmenuBuilder},
};

struct DesktopDaemonState {
    daemon: Arc<DaemonHandle>,
    app_nap: Arc<app_nap::AppNapGuard>,
    runtime_handle: tokio::runtime::Handle,
    shutdown_started: AtomicBool,
    shutdown_done: AtomicBool,
}

/// Basic runtime metadata exposed to the WebView shell.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub platform: &'static str,
    pub debug: bool,
}

#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "KingsCode",
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        debug: cfg!(debug_assertions),
    }
}

#[tauri::command]
fn open_external_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let validated = match navigation::validate_external_http_url(&url) {
        Ok(parsed) => parsed,
        Err(err) => return Err(err),
    };

    match app.opener().open_url(validated.as_str(), None::<&str>) {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("Failed to open external URL: {err}")),
    }
}

#[tauri::command]
fn get_daemon_bootstrap(
    state: tauri::State<'_, DesktopDaemonState>,
) -> Result<DaemonBootstrap, String> {
    Ok(state.daemon.bootstrap())
}

#[tauri::command]
fn open_in_editor(
    state: tauri::State<'_, DesktopDaemonState>,
    editor_id: editor::ExternalEditor,
    path: String,
) -> Result<(), String> {
    let store = &state.daemon.state().store;
    let (projects_result, threads_result) = state.runtime_handle.block_on(async {
        let projects = store.list_projects().await;
        let threads = store.list_threads(None, true).await;
        (projects, threads)
    });
    let projects = match projects_result {
        Ok(list) => list,
        Err(err) => return Err(format!("Failed to list registered workspaces: {err}")),
    };
    let threads = match threads_result {
        Ok(list) => list,
        Err(err) => return Err(format!("Failed to list registered thread worktrees: {err}")),
    };

    let mut roots: Vec<PathBuf> = projects
        .into_iter()
        .map(|project| PathBuf::from(project.root_path))
        .collect();
    for thread in threads {
        if let Some(worktree_path) = thread.worktree_path {
            roots.push(PathBuf::from(worktree_path));
        }
    }

    editor::open_in_editor(editor_id, Path::new(&path), &roots)
}

fn registered_workspace_roots(state: &DesktopDaemonState) -> Result<Vec<String>, String> {
    let store = &state.daemon.state().store;
    let (projects_result, threads_result) = state.runtime_handle.block_on(async {
        let projects = store.list_projects().await;
        let threads = store.list_threads(None, true).await;
        (projects, threads)
    });
    let projects = match projects_result {
        Ok(projects) => projects,
        Err(error) => return Err(format!("Could not list registered projects: {error}")),
    };
    let threads = match threads_result {
        Ok(threads) => threads,
        Err(error) => return Err(format!("Could not list registered worktrees: {error}")),
    };
    let mut roots: Vec<String> = projects
        .into_iter()
        .map(|project| project.root_path)
        .collect();
    for thread in threads {
        if let Some(worktree_path) = thread.worktree_path {
            roots.push(worktree_path);
        }
    }
    Ok(roots)
}

#[tauri::command]
fn filesystem_browse(partial_path: String, cwd: Option<String>) -> Result<Value, String> {
    local_fs::browse(&partial_path, cwd.as_deref())
}

#[tauri::command]
fn projects_list_entries(
    state: tauri::State<'_, DesktopDaemonState>,
    cwd: String,
    directory_path: Option<String>,
) -> Result<Value, String> {
    let directory_path = match directory_path {
        Some(path) => path,
        None => String::new(),
    };
    let roots = match registered_workspace_roots(&state) {
        Ok(roots) => roots,
        Err(error) => return Err(error),
    };
    local_fs::list_project_entries(&cwd, &directory_path, &roots)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VcsListRefsCommandInput {
    cwd: String,
    query: Option<String>,
    cursor: Option<usize>,
    include_matching_remote_refs: Option<bool>,
    ref_kind: Option<String>,
    limit: Option<usize>,
    refresh: Option<bool>,
}

#[tauri::command]
fn vcs_list_refs(
    state: tauri::State<'_, DesktopDaemonState>,
    input: VcsListRefsCommandInput,
) -> Result<Value, String> {
    // This command always reads Git directly, so the cache refresh hint needs no extra handling.
    let _ = input.refresh;
    let query = match input.query {
        Some(query) => query,
        None => String::new(),
    };
    let cursor = match input.cursor {
        Some(cursor) => cursor,
        None => 0,
    };
    let include_matching_remote_refs = match input.include_matching_remote_refs {
        Some(include) => include,
        None => false,
    };
    let ref_kind = match input.ref_kind {
        Some(kind) => kind,
        None => "all".to_string(),
    };
    let limit = match input.limit {
        Some(limit) => limit,
        None => 100,
    };
    let roots = match registered_workspace_roots(&state) {
        Ok(roots) => roots,
        Err(error) => return Err(error),
    };
    local_fs::list_git_refs(
        &input.cwd,
        &query,
        cursor,
        limit,
        include_matching_remote_refs,
        &ref_kind,
        &roots,
    )
}

#[cfg(target_os = "macos")]
fn build_macos_menu(app: &tauri::AppHandle) -> Result<Menu<tauri::Wry>, tauri::Error> {
    let about = match PredefinedMenuItem::about(app, Some("About KingsCode"), None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let services = match PredefinedMenuItem::services(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let hide = match PredefinedMenuItem::hide(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let hide_others = match PredefinedMenuItem::hide_others(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let show_all = match PredefinedMenuItem::show_all(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let quit = match PredefinedMenuItem::quit(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };

    let app_submenu = match SubmenuBuilder::new(app, "KingsCode")
        .item(&about)
        .separator()
        .item(&services)
        .separator()
        .item(&hide)
        .item(&hide_others)
        .item(&show_all)
        .separator()
        .item(&quit)
        .build()
    {
        Ok(submenu) => submenu,
        Err(err) => return Err(err),
    };

    let undo = match PredefinedMenuItem::undo(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let redo = match PredefinedMenuItem::redo(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let cut = match PredefinedMenuItem::cut(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let copy = match PredefinedMenuItem::copy(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let paste = match PredefinedMenuItem::paste(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let select_all = match PredefinedMenuItem::select_all(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };

    // Predefined Edit items are required on macOS so WKWebView text inputs retain Cmd+C/V/X/A/Z.
    let edit_submenu = match SubmenuBuilder::new(app, "Edit")
        .item(&undo)
        .item(&redo)
        .separator()
        .item(&cut)
        .item(&copy)
        .item(&paste)
        .item(&select_all)
        .build()
    {
        Ok(submenu) => submenu,
        Err(err) => return Err(err),
    };

    let minimize = match PredefinedMenuItem::minimize(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };
    let maximize = match PredefinedMenuItem::maximize(app, None) {
        Ok(item) => item,
        Err(err) => return Err(err),
    };

    // Intentionally omit CloseWindow (Cmd+W) so closing an inner panel does not exit the app.
    let window_submenu = match SubmenuBuilder::new(app, "Window")
        .item(&minimize)
        .item(&maximize)
        .build()
    {
        Ok(submenu) => submenu,
        Err(err) => return Err(err),
    };

    MenuBuilder::new(app)
        .item(&app_submenu)
        .item(&edit_submenu)
        .item(&window_submenu)
        .build()
}

fn resolve_data_dir(app: &tauri::App) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Ok(dir) = app.path().app_data_dir() {
        return Ok(dir);
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".kingscode"));
    }
    Err(Box::new(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "Could not resolve KingsCode app data directory",
    )))
}

/// Starts the KingsCode Tauri desktop application with an embedded Tokio daemon.
pub fn run() {
    let filter = match tracing_subscriber::EnvFilter::try_from_default_env() {
        Ok(env_filter) => env_filter,
        Err(_) => tracing_subscriber::EnvFilter::new("info"),
    };
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("Failed to initialize Tokio runtime: {err}");
            std::process::exit(1);
        }
    };
    let runtime_handle = runtime.handle().clone();
    // Register the single unified runtime BEFORE constructing Tauri so background tasks share one reactor.
    tauri::async_runtime::set(runtime_handle.clone());

    let setup_runtime = runtime_handle.clone();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            get_app_info,
            open_external_url,
            get_daemon_bootstrap,
            open_in_editor,
            filesystem_browse,
            projects_list_entries,
            vcs_list_refs,
        ])
        .setup(move |app| {
            let data_dir = match resolve_data_dir(app) {
                Ok(dir) => dir,
                Err(err) => return Err(err),
            };

            // Zero-race bootstrap: bind loopback synchronously BEFORE creating the WebView window.
            let std_listener = match std::net::TcpListener::bind("127.0.0.1:0") {
                Ok(listener) => listener,
                Err(err) => return Err(Box::new(err)),
            };
            if let Err(err) = std_listener.set_nonblocking(true) {
                return Err(Box::new(err));
            }

            let app_nap = Arc::new(app_nap::AppNapGuard::new());
            let app_nap_hook = Arc::clone(&app_nap);
            let mut daemon_config = DaemonConfig::new(data_dir, env!("CARGO_PKG_VERSION"));
            daemon_config.active_turns_hook = Some(Arc::new(move |active_turns| {
                app_nap_hook.set_active_turns(active_turns);
            }));

            let setup_started = std::time::Instant::now();
            let daemon = match setup_runtime.block_on(async move {
                let listener = match tokio::net::TcpListener::from_std(std_listener) {
                    Ok(l) => l,
                    Err(err) => return Err(format!("Convert loopback listener: {err}")),
                };
                match DaemonHandle::start(listener, daemon_config).await {
                    Ok(handle) => Ok(handle),
                    Err(err) => Err(err.to_string()),
                }
            }) {
                Ok(handle) => {
                    tracing::info!(
                        elapsed_ms = setup_started.elapsed().as_millis(),
                        "KingsCode embedded daemon ready"
                    );
                    handle
                }
                Err(err) => {
                    return Err(Box::new(std::io::Error::other(format!(
                        "Failed to start KingsCode embedded daemon: {err}"
                    ))));
                }
            };

            app.manage(DesktopDaemonState {
                daemon,
                app_nap,
                runtime_handle: setup_runtime.clone(),
                shutdown_started: AtomicBool::new(false),
                shutdown_done: AtomicBool::new(false),
            });

            #[cfg(target_os = "macos")]
            {
                let menu = match build_macos_menu(app.handle()) {
                    Ok(menu) => menu,
                    Err(err) => return Err(Box::new(err)),
                };
                if let Err(err) = app.set_menu(menu) {
                    return Err(Box::new(err));
                }
            }

            let mut window_builder = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App(PathBuf::from("index.html")),
            )
            .title("KingsCode")
            .inner_size(1280.0, 820.0)
            .min_inner_size(900.0, 600.0)
            .on_navigation(|url| navigation::is_allowed_navigation_url(url, cfg!(debug_assertions)))
            .on_new_window(|_url, _features| NewWindowResponse::Deny);

            #[cfg(target_os = "macos")]
            {
                window_builder = window_builder
                    .title_bar_style(TitleBarStyle::Overlay)
                    .hidden_title(true);
            }

            match window_builder.build() {
                Ok(_window) => Ok(()),
                Err(err) => Err(Box::new(err)),
            }
        });

    let app = match builder.build(tauri::generate_context!()) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("Failed to build KingsCode desktop shell: {err}");
            std::process::exit(1);
        }
    };

    app.run(move |app_handle, event| {
        if let RunEvent::ExitRequested { api, .. } = event
            && let Some(state) = app_handle.try_state::<DesktopDaemonState>()
        {
            if state.shutdown_done.load(Ordering::SeqCst) {
                return;
            }
            api.prevent_exit();

            if !state.shutdown_started.swap(true, Ordering::SeqCst) {
                let daemon = Arc::clone(&state.daemon);
                let app_nap = Arc::clone(&state.app_nap);
                let handle_clone = app_handle.clone();
                state.runtime_handle.spawn(async move {
                    let _ = tokio::time::timeout(Duration::from_secs(5), daemon.shutdown()).await;
                    app_nap.set_active_turns(0);
                    if let Some(desktop_state) = handle_clone.try_state::<DesktopDaemonState>() {
                        desktop_state.shutdown_done.store(true, Ordering::SeqCst);
                    }
                    handle_clone.exit(0);
                });
            }
        }
    });

    drop(runtime);
}
