//! External editor detection and launching locked to a closed enum, argv-only
//! process spawning, and canonicalized workspace-root boundary verification.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use kingscode_env::shell::resolve_command_in_env;

/// How long cached editor detection results are reused before re-probing the host.
pub const EDITOR_DETECTION_CACHE_TTL: Duration = Duration::from_secs(5 * 60);

/// Supported desktop editors and file managers that KingsCode can detect and launch.
/// Serde names match `EditorId` in `packages/contracts/src/editor.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalEditor {
    Cursor,
    Trae,
    Kiro,
    #[serde(rename = "vscode", alias = "vs-code")]
    VsCode,
    #[serde(rename = "vscode-insiders")]
    VsCodeInsiders,
    Vscodium,
    Zed,
    Antigravity,
    Idea,
    Aqua,
    Clion,
    Datagrip,
    Dataspell,
    Goland,
    Phpstorm,
    Pycharm,
    Rider,
    Rubymine,
    Rustrover,
    Webstorm,
    #[serde(rename = "file-manager", alias = "finder")]
    FileManager,
}

/// Editors in picker display order (matches `EDITORS` in `packages/contracts/src/editor.ts`).
pub const ALL_EDITORS: &[ExternalEditor] = &[
    ExternalEditor::Cursor,
    ExternalEditor::Trae,
    ExternalEditor::Kiro,
    ExternalEditor::VsCode,
    ExternalEditor::VsCodeInsiders,
    ExternalEditor::Vscodium,
    ExternalEditor::Zed,
    ExternalEditor::Antigravity,
    ExternalEditor::Idea,
    ExternalEditor::Aqua,
    ExternalEditor::Clion,
    ExternalEditor::Datagrip,
    ExternalEditor::Dataspell,
    ExternalEditor::Goland,
    ExternalEditor::Phpstorm,
    ExternalEditor::Pycharm,
    ExternalEditor::Rider,
    ExternalEditor::Rubymine,
    ExternalEditor::Rustrover,
    ExternalEditor::Webstorm,
    ExternalEditor::FileManager,
];

struct EditorSpec {
    cli_commands: &'static [&'static str],
    cli_base_args: &'static [&'static str],
    #[cfg(any(target_os = "macos", test))]
    macos_app_names: &'static [&'static str],
    #[cfg(any(target_os = "macos", test))]
    macos_bundle_ids: &'static [&'static str],
    #[cfg(any(target_os = "windows", test))]
    windows_local_programs: &'static [(&'static str, &'static str)],
    #[cfg(any(target_os = "windows", test))]
    windows_program_files: &'static [(&'static str, &'static str)],
}

fn editor_spec(editor: ExternalEditor) -> EditorSpec {
    match editor {
        ExternalEditor::Cursor => EditorSpec {
            cli_commands: &["cursor"],
            // Match contracts: target the IDE window rather than Cursor's Agents Window.
            cli_base_args: &["--classic"],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Cursor"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.todesktop.230313mzl4w4u92"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("cursor", "Cursor.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Trae => EditorSpec {
            cli_commands: &["trae"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Trae"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.trae.app"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Trae", "Trae.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Kiro => EditorSpec {
            cli_commands: &["kiro"],
            cli_base_args: &["ide"],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Kiro"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["dev.kiro.desktop"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Kiro", "Kiro.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::VsCode => EditorSpec {
            cli_commands: &["code"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Visual Studio Code"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.microsoft.VSCode"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Microsoft VS Code", "Code.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[("Microsoft VS Code", "Code.exe")],
        },
        ExternalEditor::VsCodeInsiders => EditorSpec {
            cli_commands: &["code-insiders"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Visual Studio Code - Insiders"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.microsoft.VSCodeInsiders"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Microsoft VS Code Insiders", "Code - Insiders.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[("Microsoft VS Code Insiders", "Code - Insiders.exe")],
        },
        ExternalEditor::Vscodium => EditorSpec {
            cli_commands: &["codium"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["VSCodium"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.vscodium"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("VSCodium", "VSCodium.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[("VSCodium", "VSCodium.exe")],
        },
        ExternalEditor::Zed => EditorSpec {
            cli_commands: &["zed", "zeditor"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Zed", "Zed Preview"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["dev.zed.Zed", "dev.zed.Zed-Preview"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Zed", "Zed.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Antigravity => EditorSpec {
            cli_commands: &["antigravity-ide", "agy-ide"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Antigravity"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.google.antigravity"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[("Antigravity", "Antigravity.exe")],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Idea => EditorSpec {
            cli_commands: &["idea"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &[
                "IntelliJ IDEA",
                "IntelliJ IDEA CE",
                "IntelliJ IDEA Ultimate",
                "IntelliJ IDEA Community Edition",
            ],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.intellij", "com.jetbrains.intellij.ce"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Aqua => EditorSpec {
            cli_commands: &["aqua"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Aqua"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.aqua"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Clion => EditorSpec {
            cli_commands: &["clion"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["CLion"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.CLion"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Datagrip => EditorSpec {
            cli_commands: &["datagrip"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["DataGrip"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.datagrip"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Dataspell => EditorSpec {
            cli_commands: &["dataspell"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["DataSpell"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.dataspell"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Goland => EditorSpec {
            cli_commands: &["goland"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["GoLand"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.goland"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Phpstorm => EditorSpec {
            cli_commands: &["phpstorm"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["PhpStorm"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.PhpStorm"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Pycharm => EditorSpec {
            cli_commands: &["pycharm"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &[
                "PyCharm",
                "PyCharm CE",
                "PyCharm Professional Edition",
                "PyCharm Community Edition",
            ],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.pycharm", "com.jetbrains.pycharm.ce"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Rider => EditorSpec {
            cli_commands: &["rider"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["Rider"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.rider"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Rubymine => EditorSpec {
            cli_commands: &["rubymine"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["RubyMine"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.rubymine"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Rustrover => EditorSpec {
            cli_commands: &["rustrover"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["RustRover"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.rustrover"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::Webstorm => EditorSpec {
            cli_commands: &["webstorm"],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &["WebStorm"],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &["com.jetbrains.WebStorm"],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
        ExternalEditor::FileManager => EditorSpec {
            cli_commands: &[],
            cli_base_args: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_app_names: &[],
            #[cfg(any(target_os = "macos", test))]
            macos_bundle_ids: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_local_programs: &[],
            #[cfg(any(target_os = "windows", test))]
            windows_program_files: &[],
        },
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LaunchTarget {
    #[cfg(any(target_os = "macos", test))]
    MacFinder,
    #[cfg(any(target_os = "macos", test))]
    MacAppBundle(PathBuf),
    #[cfg(target_os = "windows")]
    WindowsExplorer,
    CliCommand {
        program: PathBuf,
        base_args: &'static [&'static str],
    },
}

/// Returns whether `path` is a real macOS `.app` bundle outside Trash folders.
#[cfg(any(target_os = "macos", test))]
fn is_installed_macos_app_bundle(path: &Path) -> bool {
    if !path.extension().is_some_and(|ext| ext == "app") {
        return false;
    }
    for component in path.components() {
        if let std::path::Component::Normal(part) = component
            && (part == ".Trash" || part == ".Trashes")
        {
            return false;
        }
    }
    path.join("Contents").is_dir()
}

#[cfg(target_os = "macos")]
fn default_macos_app_roots(env: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = env.get("HOME")
        && !home.trim().is_empty()
    {
        let user_apps = PathBuf::from(home).join("Applications");
        roots.push(user_apps.join("JetBrains Toolbox"));
        roots.push(user_apps);
    }
    roots
}

#[cfg(target_os = "macos")]
fn lookup_macos_bundle_id(bundle_id: &str) -> Option<PathBuf> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;

    let id = NSString::from_str(bundle_id);
    let Some(url) = NSWorkspace::sharedWorkspace().URLForApplicationWithBundleIdentifier(&id)
    else {
        return None;
    };
    let Some(path_str) = url.path() else {
        return None;
    };
    let path = PathBuf::from(path_str.to_string());
    if is_installed_macos_app_bundle(&path) {
        Some(path)
    } else {
        None
    }
}

#[cfg(any(target_os = "macos", test))]
fn resolve_macos_launch_target(
    editor: ExternalEditor,
    env: &BTreeMap<String, String>,
    app_roots: &[PathBuf],
    lookup_bundle: &dyn Fn(&str) -> Option<PathBuf>,
) -> Option<LaunchTarget> {
    if editor == ExternalEditor::FileManager {
        return Some(LaunchTarget::MacFinder);
    }
    let spec = editor_spec(editor);
    for root in app_roots {
        for app_name in spec.macos_app_names {
            let candidate = root.join(format!("{app_name}.app"));
            if is_installed_macos_app_bundle(&candidate) {
                return Some(LaunchTarget::MacAppBundle(candidate));
            }
        }
    }
    for bundle_id in spec.macos_bundle_ids {
        if let Some(bundle_path) = lookup_bundle(bundle_id)
            && is_installed_macos_app_bundle(&bundle_path)
        {
            return Some(LaunchTarget::MacAppBundle(bundle_path));
        }
    }
    resolve_cli_launch_target(spec.cli_commands, spec.cli_base_args, env)
}

#[cfg(any(target_os = "windows", test))]
fn resolve_windows_fallback_exe(
    spec: &EditorSpec,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    if let Some(local_app_data) = env.get("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        let programs_dir = PathBuf::from(local_app_data).join("Programs");
        for (dir, exe) in spec.windows_local_programs {
            let candidate = programs_dir.join(dir).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let program_files = match env.get("ProgramFiles") {
        Some(val) if !val.trim().is_empty() => Some(val.as_str()),
        _ => match env.get("PROGRAMFILES") {
            Some(val) if !val.trim().is_empty() => Some(val.as_str()),
            _ => None,
        },
    };
    if let Some(program_files_dir) = program_files {
        let base = PathBuf::from(program_files_dir);
        for (dir, exe) in spec.windows_program_files {
            let candidate = base.join(dir).join(exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_cli_launch_target(
    cli_commands: &'static [&'static str],
    cli_base_args: &'static [&'static str],
    env: &BTreeMap<String, String>,
) -> Option<LaunchTarget> {
    for cmd in cli_commands {
        if let Some(program) = resolve_command_in_env(cmd, env) {
            return Some(LaunchTarget::CliCommand {
                program,
                base_args: cli_base_args,
            });
        }
    }
    None
}

fn resolve_launch_target(
    editor: ExternalEditor,
    env: &BTreeMap<String, String>,
) -> Option<LaunchTarget> {
    #[cfg(target_os = "macos")]
    {
        let app_roots = default_macos_app_roots(env);
        resolve_macos_launch_target(editor, env, &app_roots, &lookup_macos_bundle_id)
    }

    #[cfg(target_os = "windows")]
    {
        if editor == ExternalEditor::FileManager {
            return Some(LaunchTarget::WindowsExplorer);
        }
        let spec = editor_spec(editor);
        if let Some(target) = resolve_cli_launch_target(spec.cli_commands, spec.cli_base_args, env)
        {
            return Some(target);
        }
        resolve_windows_fallback_exe(&spec, env).map(|program| LaunchTarget::CliCommand {
            program,
            base_args: &[],
        })
    }

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        if editor == ExternalEditor::FileManager {
            return resolve_cli_launch_target(&["xdg-open"], &[], env);
        }
        let spec = editor_spec(editor);
        resolve_cli_launch_target(spec.cli_commands, spec.cli_base_args, env)
    }
}

/// Detects which supported external editors and file managers are installed on this machine.
pub fn detect_installed_editors(env: &BTreeMap<String, String>) -> Vec<ExternalEditor> {
    ALL_EDITORS
        .iter()
        .copied()
        .filter(|editor| resolve_launch_target(*editor, env).is_some())
        .collect()
}

#[derive(Debug, Clone)]
struct CachedEditors {
    editors: Vec<ExternalEditor>,
    cached_at: Instant,
}

/// Thread-safe TTL cache for detected external editors.
///
/// Recovers from a poisoned mutex by discarding the stale entry so callers still receive
/// a fresh scan without panicking.
#[derive(Debug, Default)]
pub struct EditorDetectionCache {
    entry: Mutex<Option<CachedEditors>>,
}

impl EditorDetectionCache {
    /// Creates an empty editor detection cache.
    pub const fn new() -> Self {
        Self {
            entry: Mutex::new(None),
        }
    }

    /// Returns cached editors if fresh within `ttl` and `!force_refresh`, otherwise runs
    /// `probe` outside the mutex lock and updates the cache.
    pub fn get_or_detect_with<F>(
        &self,
        now: Instant,
        ttl: Duration,
        force_refresh: bool,
        probe: F,
    ) -> Vec<ExternalEditor>
    where
        F: FnOnce() -> Vec<ExternalEditor>,
    {
        if !force_refresh {
            let cached = match self.entry.lock() {
                Ok(guard) => guard.as_ref().and_then(|entry| {
                    if now.saturating_duration_since(entry.cached_at) < ttl {
                        Some(entry.editors.clone())
                    } else {
                        None
                    }
                }),
                Err(poisoned) => {
                    let mut guard = poisoned.into_inner();
                    *guard = None;
                    None
                }
            };
            if let Some(editors) = cached {
                return editors;
            }
        }

        let detected = probe();
        let updated = CachedEditors {
            editors: detected.clone(),
            cached_at: now,
        };
        match self.entry.lock() {
            Ok(mut guard) => *guard = Some(updated),
            Err(poisoned) => *poisoned.into_inner() = Some(updated),
        }
        detected
    }

    /// Clears any cached detection result so the next lookup re-probes.
    pub fn invalidate(&self) {
        match self.entry.lock() {
            Ok(mut guard) => *guard = None,
            Err(poisoned) => *poisoned.into_inner() = None,
        }
    }
}

fn global_editor_cache() -> &'static EditorDetectionCache {
    static CACHE: OnceLock<EditorDetectionCache> = OnceLock::new();
    CACHE.get_or_init(EditorDetectionCache::new)
}

/// Detects installed editors, reusing a cached result for `EDITOR_DETECTION_CACHE_TTL`
/// unless `force_refresh` is true.
pub fn detect_installed_editors_cached(
    env: &BTreeMap<String, String>,
    force_refresh: bool,
) -> Vec<ExternalEditor> {
    global_editor_cache().get_or_detect_with(
        Instant::now(),
        EDITOR_DETECTION_CACHE_TTL,
        force_refresh,
        || detect_installed_editors(env),
    )
}

/// Clears the global installed-editors cache so the next query re-probes the host.
pub fn invalidate_detected_editors_cache() {
    global_editor_cache().invalidate();
}

/// Validates that `target` resolves inside one of `registered_roots`, rejecting
/// `..` traversal, symlink escapes, and paths outside registered workspaces.
pub fn validate_workspace_path(
    target: &Path,
    registered_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    if registered_roots.is_empty() {
        return Err("No registered workspaces available for external open".to_string());
    }

    let canonical_target = match fs::canonicalize(target) {
        Ok(path) => path,
        Err(err) => {
            return Err(format!(
                "Cannot resolve target path '{}': {err}",
                target.display()
            ));
        }
    };

    for root in registered_roots {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        if canonical_target.starts_with(&canonical_root) {
            return Ok(canonical_target);
        }
    }

    Err(format!(
        "Path '{}' is outside registered workspaces",
        canonical_target.display()
    ))
}

/// Opens a validated workspace path inside the chosen external editor or file manager
/// without invoking a shell.
pub fn open_in_editor(
    editor: ExternalEditor,
    target: &Path,
    registered_roots: &[PathBuf],
    env: &BTreeMap<String, String>,
) -> Result<(), String> {
    let canonical_target = match validate_workspace_path(target, registered_roots) {
        Ok(path) => path,
        Err(err) => return Err(err),
    };
    let Some(launch_target) = resolve_launch_target(editor, env) else {
        invalidate_detected_editors_cache();
        return Err(format!("External editor '{editor:?}' is not installed"));
    };

    let target_arg = canonical_target.to_string_lossy().into_owned();
    let mut command = build_launch_command(launch_target, &target_arg, &canonical_target, env);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    match command.spawn() {
        Ok(_child) => Ok(()),
        Err(err) => {
            if err.kind() == std::io::ErrorKind::NotFound {
                invalidate_detected_editors_cache();
            }
            Err(format!("Failed to launch external editor: {err}"))
        }
    }
}

fn build_launch_command(
    launch_target: LaunchTarget,
    target_arg: &str,
    canonical_target: &Path,
    env: &BTreeMap<String, String>,
) -> Command {
    match launch_target {
        #[cfg(any(target_os = "macos", test))]
        LaunchTarget::MacFinder => {
            let mut cmd = Command::new("open");
            if canonical_target.is_dir() {
                cmd.arg(target_arg);
            } else {
                cmd.args(["-R", target_arg]);
            }
            cmd
        }
        #[cfg(any(target_os = "macos", test))]
        LaunchTarget::MacAppBundle(bundle_path) => {
            let mut cmd = Command::new("open");
            cmd.arg("-a").arg(bundle_path).arg(target_arg);
            cmd
        }
        #[cfg(target_os = "windows")]
        LaunchTarget::WindowsExplorer => {
            let _ = canonical_target;
            let mut cmd = Command::new("explorer");
            cmd.arg(target_arg);
            cmd
        }
        LaunchTarget::CliCommand { program, base_args } => {
            let _ = canonical_target;
            let mut cmd = Command::new(program);
            kingscode_env::shell::hide_std_console_window(&mut cmd);
            cmd.args(base_args).arg(target_arg).envs(env);
            cmd
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ALL_EDITORS, ExternalEditor, LaunchTarget, editor_spec, is_installed_macos_app_bundle,
        resolve_macos_launch_target, resolve_windows_fallback_exe, validate_workspace_path,
    };
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn ok_or_panic<T, E: std::fmt::Debug>(res: Result<T, E>, ctx: &str) -> T {
        match res {
            Ok(val) => val,
            Err(err) => panic!("{ctx}: {err:?}"),
        }
    }

    fn create_fake_macos_app(root: &Path, name: &str) -> PathBuf {
        let bundle = root.join(format!("{name}.app"));
        ok_or_panic(
            fs::create_dir_all(bundle.join("Contents")),
            "create app bundle",
        );
        bundle
    }

    #[cfg(unix)]
    fn create_fake_executable(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join(name);
        ok_or_panic(fs::write(&path, "#!/bin/sh\nexit 0\n"), "write fake bin");
        ok_or_panic(
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)),
            "chmod fake bin",
        );
        path
    }

    #[test]
    fn serde_roundtrips_all_contract_editor_ids_and_legacy_aliases() {
        let expected_ids = [
            (ExternalEditor::Cursor, "cursor"),
            (ExternalEditor::Trae, "trae"),
            (ExternalEditor::Kiro, "kiro"),
            (ExternalEditor::VsCode, "vscode"),
            (ExternalEditor::VsCodeInsiders, "vscode-insiders"),
            (ExternalEditor::Vscodium, "vscodium"),
            (ExternalEditor::Zed, "zed"),
            (ExternalEditor::Antigravity, "antigravity"),
            (ExternalEditor::Idea, "idea"),
            (ExternalEditor::Aqua, "aqua"),
            (ExternalEditor::Clion, "clion"),
            (ExternalEditor::Datagrip, "datagrip"),
            (ExternalEditor::Dataspell, "dataspell"),
            (ExternalEditor::Goland, "goland"),
            (ExternalEditor::Phpstorm, "phpstorm"),
            (ExternalEditor::Pycharm, "pycharm"),
            (ExternalEditor::Rider, "rider"),
            (ExternalEditor::Rubymine, "rubymine"),
            (ExternalEditor::Rustrover, "rustrover"),
            (ExternalEditor::Webstorm, "webstorm"),
            (ExternalEditor::FileManager, "file-manager"),
        ];

        assert_eq!(expected_ids.len(), ALL_EDITORS.len());
        for (variant, id) in expected_ids {
            let serialized = ok_or_panic(serde_json::to_string(&variant), "serialize editor");
            assert_eq!(serialized, format!("\"{id}\""));
            let deserialized: ExternalEditor =
                ok_or_panic(serde_json::from_str(&serialized), "deserialize editor");
            assert_eq!(deserialized, variant);
        }

        let legacy_finder: ExternalEditor =
            ok_or_panic(serde_json::from_str("\"finder\""), "legacy finder alias");
        assert_eq!(legacy_finder, ExternalEditor::FileManager);

        let legacy_vscode: ExternalEditor =
            ok_or_panic(serde_json::from_str("\"vs-code\""), "legacy vs-code alias");
        assert_eq!(legacy_vscode, ExternalEditor::VsCode);
    }

    #[test]
    fn macos_detection_only_reports_installed_app_bundles_and_rejects_trash() {
        let apps_dir = ok_or_panic(tempfile::tempdir(), "apps tempdir");
        let trash_dir = ok_or_panic(tempfile::tempdir(), "trash tempdir");
        let cursor_bundle = create_fake_macos_app(apps_dir.path(), "Cursor");
        let trashed_zed = create_fake_macos_app(&trash_dir.path().join(".Trash"), "Zed");
        // An empty `.app` directory without `Contents` is not a valid bundle.
        ok_or_panic(
            fs::create_dir_all(apps_dir.path().join("Visual Studio Code.app")),
            "create incomplete vscode app",
        );

        assert!(!is_installed_macos_app_bundle(&trashed_zed));

        let empty_env = BTreeMap::new();
        let roots = vec![apps_dir.path().to_path_buf()];
        let lookup = |bundle_id: &str| {
            if bundle_id == "dev.zed.Zed" {
                Some(trashed_zed.clone())
            } else {
                None
            }
        };

        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::Cursor, &empty_env, &roots, &lookup),
            Some(LaunchTarget::MacAppBundle(cursor_bundle))
        );
        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::VsCode, &empty_env, &roots, &lookup),
            None
        );
        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::Zed, &empty_env, &roots, &lookup),
            None
        );
        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::FileManager, &empty_env, &roots, &lookup),
            Some(LaunchTarget::MacFinder)
        );
    }

    #[cfg(unix)]
    #[test]
    fn macos_detection_falls_back_to_cli_and_ignores_dangling_symlinks() {
        let apps_dir = ok_or_panic(tempfile::tempdir(), "empty apps tempdir");
        let bin_dir = ok_or_panic(tempfile::tempdir(), "bin tempdir");
        let zed_bin = create_fake_executable(bin_dir.path(), "zed");

        let dangling_code = bin_dir.path().join("code");
        ok_or_panic(
            std::os::unix::fs::symlink(bin_dir.path().join("does-not-exist"), &dangling_code),
            "create dangling code symlink",
        );

        let mut env = BTreeMap::new();
        env.insert(
            "PATH".to_string(),
            bin_dir.path().to_string_lossy().into_owned(),
        );

        let roots = vec![apps_dir.path().to_path_buf()];
        let no_bundle = |_bundle_id: &str| None;

        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::Zed, &env, &roots, &no_bundle),
            Some(LaunchTarget::CliCommand {
                program: zed_bin,
                base_args: &[],
            })
        );
        assert_eq!(
            resolve_macos_launch_target(ExternalEditor::VsCode, &env, &roots, &no_bundle),
            None
        );
    }

    #[test]
    fn windows_fallback_finds_installed_exe_under_localappdata_and_program_files() {
        let local_app_data = ok_or_panic(tempfile::tempdir(), "localappdata tempdir");
        let program_files = ok_or_panic(tempfile::tempdir(), "programfiles tempdir");
        let cursor_exe = local_app_data
            .path()
            .join("Programs")
            .join("cursor")
            .join("Cursor.exe");
        let Some(cursor_parent) = cursor_exe.parent() else {
            panic!("expected cursor parent");
        };
        ok_or_panic(fs::create_dir_all(cursor_parent), "create cursor dir");
        ok_or_panic(fs::write(&cursor_exe, "exe"), "write cursor exe");

        let vscode_exe = program_files
            .path()
            .join("Microsoft VS Code")
            .join("Code.exe");
        let Some(vscode_parent) = vscode_exe.parent() else {
            panic!("expected vscode parent");
        };
        ok_or_panic(fs::create_dir_all(vscode_parent), "create vscode dir");
        ok_or_panic(fs::write(&vscode_exe, "exe"), "write vscode exe");

        let mut env = BTreeMap::new();
        env.insert(
            "LOCALAPPDATA".to_string(),
            local_app_data.path().to_string_lossy().into_owned(),
        );
        env.insert(
            "ProgramFiles".to_string(),
            program_files.path().to_string_lossy().into_owned(),
        );

        assert_eq!(
            resolve_windows_fallback_exe(&editor_spec(ExternalEditor::Cursor), &env),
            Some(cursor_exe)
        );
        assert_eq!(
            resolve_windows_fallback_exe(&editor_spec(ExternalEditor::VsCode), &env),
            Some(vscode_exe)
        );
        assert_eq!(
            resolve_windows_fallback_exe(&editor_spec(ExternalEditor::Zed), &env),
            None
        );
    }

    #[test]
    fn accepts_valid_path_inside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let file_path = root_dir.path().join("src").join("main.rs");
        let Some(parent) = file_path.parent() else {
            panic!("expected parent");
        };
        ok_or_panic(fs::create_dir_all(parent), "create src dir");
        ok_or_panic(fs::write(&file_path, "fn main() {}"), "write file");

        let roots = vec![root_dir.path().to_path_buf()];
        let validated = ok_or_panic(
            validate_workspace_path(&file_path, &roots),
            "valid file in workspace",
        );
        let canon_root = ok_or_panic(fs::canonicalize(root_dir.path()), "canon root");
        assert!(validated.starts_with(&canon_root));
    }

    #[test]
    fn rejects_parent_traversal_outside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let secret = outside_dir.path().join("secret.txt");
        ok_or_panic(fs::write(&secret, "secret"), "write outside secret");

        let mut traversal = PathBuf::from(root_dir.path());
        traversal.push("..");
        if let Some(name) = outside_dir.path().file_name() {
            traversal.push(name);
            traversal.push("secret.txt");
        }

        let roots = vec![root_dir.path().to_path_buf()];
        assert!(validate_workspace_path(&traversal, &roots).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escape_outside_registered_root() {
        let root_dir = ok_or_panic(tempfile::tempdir(), "root tempdir");
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let secret = outside_dir.path().join("secret.txt");
        ok_or_panic(fs::write(&secret, "secret"), "write secret");

        let link_path = root_dir.path().join("escape_link");
        ok_or_panic(
            std::os::unix::fs::symlink(&secret, &link_path),
            "create symlink",
        );

        let roots = vec![root_dir.path().to_path_buf()];
        assert!(validate_workspace_path(&link_path, &roots).is_err());
    }

    #[test]
    fn rejects_unregistered_workspace_paths() {
        let outside_dir = ok_or_panic(tempfile::tempdir(), "outside tempdir");
        let file = outside_dir.path().join("foo.txt");
        ok_or_panic(fs::write(&file, "x"), "write foo");

        assert!(validate_workspace_path(&file, &[]).is_err());

        let registered = ok_or_panic(tempfile::tempdir(), "registered tempdir");
        assert!(validate_workspace_path(&file, &[registered.path().to_path_buf()]).is_err());
    }

    #[test]
    fn editor_detection_cache_respects_ttl_refresh_invalidation_and_poisoning() {
        use super::EditorDetectionCache;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        let cache = Arc::new(EditorDetectionCache::new());
        let probes = AtomicUsize::new(0);
        let ttl = Duration::from_secs(300);
        let t0 = Instant::now();

        let first = cache.get_or_detect_with(t0, ttl, false, || {
            probes.fetch_add(1, Ordering::SeqCst);
            vec![ExternalEditor::Cursor, ExternalEditor::FileManager]
        });
        assert_eq!(
            first,
            vec![ExternalEditor::Cursor, ExternalEditor::FileManager]
        );
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // Within TTL: returns cached result without calling probe.
        let cached = cache.get_or_detect_with(t0 + Duration::from_secs(299), ttl, false, || {
            probes.fetch_add(1, Ordering::SeqCst);
            vec![ExternalEditor::Zed]
        });
        assert_eq!(
            cached,
            vec![ExternalEditor::Cursor, ExternalEditor::FileManager]
        );
        assert_eq!(probes.load(Ordering::SeqCst), 1);

        // Force refresh bypasses a fresh cache entry and replaces it.
        let refreshed = cache.get_or_detect_with(t0 + Duration::from_secs(10), ttl, true, || {
            probes.fetch_add(1, Ordering::SeqCst);
            vec![ExternalEditor::Zed]
        });
        assert_eq!(refreshed, vec![ExternalEditor::Zed]);
        assert_eq!(probes.load(Ordering::SeqCst), 2);

        // At TTL boundary from the refresh time (t0 + 10s + 300s): expires and re-probes.
        let expired = cache.get_or_detect_with(t0 + Duration::from_secs(310), ttl, false, || {
            probes.fetch_add(1, Ordering::SeqCst);
            vec![ExternalEditor::VsCode]
        });
        assert_eq!(expired, vec![ExternalEditor::VsCode]);
        assert_eq!(probes.load(Ordering::SeqCst), 3);

        // Explicit invalidation forces next call to re-probe even within TTL.
        cache.invalidate();
        let after_invalidation =
            cache.get_or_detect_with(t0 + Duration::from_secs(311), ttl, false, || {
                probes.fetch_add(1, Ordering::SeqCst);
                vec![ExternalEditor::Antigravity]
            });
        assert_eq!(after_invalidation, vec![ExternalEditor::Antigravity]);
        assert_eq!(probes.load(Ordering::SeqCst), 4);

        // Poison the inner mutex on another thread and verify recovery succeeds without panicking.
        let cache_for_panic = Arc::clone(&cache);
        let _ = std::thread::spawn(move || {
            let _guard = cache_for_panic.entry.lock();
            panic!("intentional poison for test");
        })
        .join();
        let after_poison =
            cache.get_or_detect_with(t0 + Duration::from_secs(312), ttl, false, || {
                probes.fetch_add(1, Ordering::SeqCst);
                vec![ExternalEditor::FileManager]
            });
        assert_eq!(after_poison, vec![ExternalEditor::FileManager]);
        assert_eq!(probes.load(Ordering::SeqCst), 5);
    }
}
