//! TypeScript binding exporter using `ts-rs` to keep `packages/protocol/src`
//! mechanically synchronized with `crates/protocol`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ts_rs::TS;

use crate::{
    AcpAgentConfig, AgentAccount, AgentAuthMethod, AgentAuthMethodKind, AgentAuthState,
    AgentConfigChoice, AgentConfigOption, AgentConfigValue, AgentInstall, AgentInstallParams,
    AgentInstallPhase, AgentInstallResult, AgentLogin, AgentLoginIdParams, AgentLoginInputParams,
    AgentLoginPhase, AgentLoginResult, AgentLoginStartParams, AgentLogoutParams, AgentProbe,
    AgentProbeParams, AgentProbeResult, AppSettings, ApprovalDecision, ApprovalRespondParams,
    ApprovalRespondResult, ApprovalStatus, AttachmentRef, ClientFrame, DaemonBootstrap,
    DurableEvent, EnvHealth, EphemeralDelta, InFlightMessage, InFlightSnapshot, PROTOCOL_VERSION,
    PendingApproval, PlanEntry, Project, ProjectAddParams, ProjectAddResult, ProjectListResult,
    ProjectRemoveParams, ProjectRemoveResult, ProjectUpdateParams, ProjectUpdateResult,
    ProviderKind, RpcError, ServerFrame, SystemInfo, SystemSettingsGetResult,
    SystemSettingsSetParams, SystemSettingsSetResult, SystemUiSettingsGetResult,
    SystemUiSettingsSetParams, SystemUiSettingsSetResult, Thread, ThreadArchiveParams,
    ThreadArchiveResult, ThreadCreateParams, ThreadCreateResult, ThreadDeleteParams,
    ThreadDeleteResult, ThreadEventRecord, ThreadGetParams, ThreadGetResult, ThreadListParams,
    ThreadListResult, ThreadRenameParams, ThreadRenameResult, ThreadStatus, ThreadSubscribeParams,
    ThreadSubscribeResult, ThreadUnsubscribeParams, ThreadUnsubscribeResult,
    ThreadsSubscribeResult, ToolProbeStatus, Turn, TurnInterruptParams, TurnInterruptResult,
    TurnSendParams, TurnSendResult, TurnStatus, WorkspaceMode,
};

fn export_one<T: TS + 'static>(dir: &Path) -> Result<(), String> {
    match T::export_all_to(dir) {
        Ok(()) => Ok(()),
        Err(err) => Err(format!("failed to export TypeScript binding: {err}")),
    }
}

fn collect_ts_files(
    root: &Path,
    current: &Path,
    out: &mut BTreeSet<PathBuf>,
) -> Result<(), String> {
    let entries = match fs::read_dir(current) {
        Ok(entries) => entries,
        Err(err) => {
            return Err(format!(
                "failed to read directory {}: {err}",
                current.display()
            ));
        }
    };
    for entry_result in entries {
        let entry = match entry_result {
            Ok(entry) => entry,
            Err(err) => return Err(format!("failed to read directory entry: {err}")),
        };
        let path = entry.path();
        if path.is_dir() {
            if let Err(err) = collect_ts_files(root, &path, out) {
                return Err(err);
            }
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("ts") {
            let rel = match path.strip_prefix(root) {
                Ok(rel) => rel.to_path_buf(),
                Err(err) => return Err(format!("failed to compute relative path: {err}")),
            };
            out.insert(rel);
        }
    }
    Ok(())
}

/// Exports all protocol TypeScript bindings and `index.ts` into `package_src_dir`.
///
/// Clears any stale generated `.ts` files under `package_src_dir/generated` first so
/// deleted or renamed Rust types never linger.
pub fn export_typescript_bindings(package_src_dir: &Path) -> Result<(), String> {
    let generated_dir = package_src_dir.join("generated");
    if generated_dir.exists()
        && let Err(err) = fs::remove_dir_all(&generated_dir)
    {
        return Err(format!(
            "failed to clear {}: {err}",
            generated_dir.display()
        ));
    }
    if let Err(err) = fs::create_dir_all(&generated_dir) {
        return Err(format!(
            "failed to create {}: {err}",
            generated_dir.display()
        ));
    }

    type ExporterFn = fn(&Path) -> Result<(), String>;
    let exporters: [ExporterFn; 83] = [
        export_one::<DaemonBootstrap>,
        export_one::<RpcError>,
        export_one::<ClientFrame>,
        export_one::<ServerFrame>,
        export_one::<WorkspaceMode>,
        export_one::<ProviderKind>,
        export_one::<ThreadStatus>,
        export_one::<TurnStatus>,
        export_one::<ApprovalStatus>,
        export_one::<ApprovalDecision>,
        export_one::<Project>,
        export_one::<Thread>,
        export_one::<Turn>,
        export_one::<PendingApproval>,
        export_one::<AttachmentRef>,
        export_one::<PlanEntry>,
        export_one::<InFlightMessage>,
        export_one::<InFlightSnapshot>,
        export_one::<ThreadEventRecord>,
        export_one::<SystemInfo>,
        export_one::<ToolProbeStatus>,
        export_one::<AcpAgentConfig>,
        export_one::<EnvHealth>,
        export_one::<AppSettings>,
        export_one::<DurableEvent>,
        export_one::<EphemeralDelta>,
        export_one::<SystemSettingsGetResult>,
        export_one::<SystemSettingsSetParams>,
        export_one::<SystemSettingsSetResult>,
        export_one::<SystemUiSettingsGetResult>,
        export_one::<SystemUiSettingsSetParams>,
        export_one::<SystemUiSettingsSetResult>,
        export_one::<ProjectListResult>,
        export_one::<ProjectAddParams>,
        export_one::<ProjectAddResult>,
        export_one::<ProjectUpdateParams>,
        export_one::<ProjectUpdateResult>,
        export_one::<ProjectRemoveParams>,
        export_one::<ProjectRemoveResult>,
        export_one::<ThreadListParams>,
        export_one::<ThreadListResult>,
        export_one::<ThreadCreateParams>,
        export_one::<ThreadCreateResult>,
        export_one::<ThreadGetParams>,
        export_one::<ThreadGetResult>,
        export_one::<ThreadRenameParams>,
        export_one::<ThreadRenameResult>,
        export_one::<ThreadArchiveParams>,
        export_one::<ThreadArchiveResult>,
        export_one::<ThreadDeleteParams>,
        export_one::<ThreadDeleteResult>,
        export_one::<ThreadSubscribeParams>,
        export_one::<ThreadSubscribeResult>,
        export_one::<ThreadUnsubscribeParams>,
        export_one::<ThreadUnsubscribeResult>,
        export_one::<ThreadsSubscribeResult>,
        export_one::<TurnSendParams>,
        export_one::<TurnSendResult>,
        export_one::<TurnInterruptParams>,
        export_one::<TurnInterruptResult>,
        export_one::<ApprovalRespondParams>,
        export_one::<ApprovalRespondResult>,
        export_one::<AgentConfigValue>,
        export_one::<AgentConfigChoice>,
        export_one::<AgentConfigOption>,
        export_one::<AgentAuthState>,
        export_one::<AgentAccount>,
        export_one::<AgentAuthMethodKind>,
        export_one::<AgentAuthMethod>,
        export_one::<AgentProbe>,
        export_one::<AgentProbeParams>,
        export_one::<AgentProbeResult>,
        export_one::<AgentLoginPhase>,
        export_one::<AgentLogin>,
        export_one::<AgentLoginStartParams>,
        export_one::<AgentLoginIdParams>,
        export_one::<AgentLoginInputParams>,
        export_one::<AgentLoginResult>,
        export_one::<AgentLogoutParams>,
        export_one::<AgentInstallPhase>,
        export_one::<AgentInstall>,
        export_one::<AgentInstallParams>,
        export_one::<AgentInstallResult>,
    ];
    for exporter in exporters {
        if let Err(err) = exporter(&generated_dir) {
            return Err(err);
        }
    }

    let mut generated_files = BTreeSet::new();
    if let Err(err) = collect_ts_files(&generated_dir, &generated_dir, &mut generated_files) {
        return Err(err);
    }

    let mut index_lines = vec![
        "// Auto-generated by `cargo run -p kingscode-protocol --bin export_ts`. Do not edit manually."
            .to_string(),
        format!("export const PROTOCOL_VERSION = {PROTOCOL_VERSION} as const;"),
    ];

    for rel in generated_files {
        let Some(stem) = rel.with_extension("").to_str().map(str::to_string) else {
            return Err(format!(
                "non-UTF-8 generated binding path: {}",
                rel.display()
            ));
        };
        let import_path = stem.replace('\\', "/");
        if import_path == "serde_json/JsonValue" {
            index_lines.push(
                "export type { JsonValue } from \"./generated/serde_json/JsonValue\";".to_string(),
            );
        } else {
            let Some(type_name) = rel
                .file_stem()
                .and_then(|name| name.to_str())
                .map(str::to_string)
            else {
                return Err(format!("invalid generated filename: {}", rel.display()));
            };
            index_lines.push(format!(
                "export type {{ {type_name} }} from \"./generated/{import_path}\";"
            ));
        }
    }
    index_lines.push(String::new());

    let index_path = package_src_dir.join("index.ts");
    if let Err(err) = fs::write(&index_path, index_lines.join("\n")) {
        return Err(format!("failed to write {}: {err}", index_path.display()));
    }

    Ok(())
}

/// Collects every `.ts` file under `package_src_dir` recursively mapped to its contents.
pub fn snapshot_ts_tree(package_src_dir: &Path) -> Result<Vec<(PathBuf, String)>, String> {
    let mut files = BTreeSet::new();
    if let Err(err) = collect_ts_files(package_src_dir, package_src_dir, &mut files) {
        return Err(err);
    }
    let mut result = Vec::with_capacity(files.len());
    for rel in files {
        let abs = package_src_dir.join(&rel);
        let content = match fs::read_to_string(&abs) {
            Ok(content) => content,
            Err(err) => return Err(format!("failed to read {}: {err}", abs.display())),
        };
        result.push((rel, content));
    }
    Ok(result)
}
