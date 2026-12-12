//! Permission scopes for paired remote clients and the scope required by each daemon RPC method.
//!
//! This module is intentionally pure: WebSocket dispatch and HTTP authentication use the same
//! lookup without depending on runtime state.

use serde::{Deserialize, Serialize};

/// A permission granted to an authenticated remote client.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AuthScope {
    #[serde(rename = "orchestration:read")]
    OrchestrationRead,
    #[serde(rename = "orchestration:operate")]
    OrchestrationOperate,
    #[serde(rename = "settings:write")]
    SettingsWrite,
    #[serde(rename = "providers:manage")]
    ProvidersManage,
    #[serde(rename = "environment:maintain")]
    EnvironmentMaintain,
    #[serde(rename = "preview:operate")]
    PreviewOperate,
    #[serde(rename = "diagnostics:read")]
    DiagnosticsRead,
    #[serde(rename = "terminal:read")]
    TerminalRead,
    #[serde(rename = "terminal:operate")]
    TerminalOperate,
    #[serde(rename = "source-control:write")]
    SourceControlWrite,
    #[serde(rename = "filesystem:read")]
    FilesystemRead,
    #[serde(rename = "filesystem:write")]
    FilesystemWrite,
    #[serde(rename = "access:read")]
    AccessRead,
    #[serde(rename = "access:write")]
    AccessWrite,
}

impl AuthScope {
    /// Every scope, in the order above. The local desktop launch token and "owner" pairings get all of these.
    pub const ALL: [AuthScope; 14] = [
        AuthScope::OrchestrationRead,
        AuthScope::OrchestrationOperate,
        AuthScope::SettingsWrite,
        AuthScope::ProvidersManage,
        AuthScope::EnvironmentMaintain,
        AuthScope::PreviewOperate,
        AuthScope::DiagnosticsRead,
        AuthScope::TerminalRead,
        AuthScope::TerminalOperate,
        AuthScope::SourceControlWrite,
        AuthScope::FilesystemRead,
        AuthScope::FilesystemWrite,
        AuthScope::AccessRead,
        AuthScope::AccessWrite,
    ];

    /// Returns the stable OAuth and JSON representation of this scope.
    pub fn as_str(self) -> &'static str {
        match self {
            AuthScope::OrchestrationRead => "orchestration:read",
            AuthScope::OrchestrationOperate => "orchestration:operate",
            AuthScope::SettingsWrite => "settings:write",
            AuthScope::ProvidersManage => "providers:manage",
            AuthScope::EnvironmentMaintain => "environment:maintain",
            AuthScope::PreviewOperate => "preview:operate",
            AuthScope::DiagnosticsRead => "diagnostics:read",
            AuthScope::TerminalRead => "terminal:read",
            AuthScope::TerminalOperate => "terminal:operate",
            AuthScope::SourceControlWrite => "source-control:write",
            AuthScope::FilesystemRead => "filesystem:read",
            AuthScope::FilesystemWrite => "filesystem:write",
            AuthScope::AccessRead => "access:read",
            AuthScope::AccessWrite => "access:write",
        }
    }

    /// Parses a scope's stable OAuth and JSON representation, rejecting unknown values.
    pub fn parse(value: &str) -> Option<AuthScope> {
        AuthScope::ALL
            .into_iter()
            .find(|scope| scope.as_str() == value)
    }

    /// Reports whether the legacy T3 `scopes` response field includes this scope.
    pub fn is_legacy(self) -> bool {
        matches!(
            self,
            AuthScope::OrchestrationRead
                | AuthScope::OrchestrationOperate
                | AuthScope::TerminalOperate
                | AuthScope::AccessRead
                | AuthScope::AccessWrite
        )
    }
}

/// Parses space- or comma-separated OAuth `scope` values, dropping unknown entries and duplicates.
///
/// Each input item may contain one scope or a separator-delimited list. Results are sorted in
/// [`AuthScope::ALL`] order.
pub fn parse_scope_list<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<AuthScope> {
    let mut scopes = Vec::new();
    for value in values {
        for scope_name in
            value.split(|character: char| character.is_whitespace() || character == ',')
        {
            if let Some(scope) =
                AuthScope::parse(scope_name).filter(|scope| !scopes.contains(scope))
            {
                scopes.push(scope);
            }
        }
    }
    scopes.sort_unstable();
    scopes
}

/// Formats scopes as a space-joined OAuth `scope` value in [`AuthScope::ALL`] order.
///
/// Duplicate scopes are emitted once.
pub fn format_scope_list(scopes: &[AuthScope]) -> String {
    AuthScope::ALL
        .into_iter()
        .filter(|scope| scopes.contains(scope))
        .map(AuthScope::as_str)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Returns the scope a non-owner client needs to call the WebSocket RPC `method`.
///
/// Unknown and future methods require [`AuthScope::OrchestrationOperate`] so a read-only client
/// cannot invoke an operation whose permissions have not yet been classified.
pub fn required_scope_for_method(method: &str) -> AuthScope {
    match method {
        "system.info" => AuthScope::OrchestrationRead,
        "system.ping" => AuthScope::OrchestrationRead,
        "usage.summary" => AuthScope::OrchestrationRead,
        "usage.refresh_rates" => AuthScope::OrchestrationRead,
        "server.discover_source_control" => AuthScope::OrchestrationRead,
        "system.settings_get" => AuthScope::OrchestrationRead,
        "system.ui_settings_get" => AuthScope::OrchestrationRead,
        "storage.cleanup_report" => AuthScope::OrchestrationRead,
        "telemetry.status" => AuthScope::OrchestrationRead,
        "project.list" => AuthScope::OrchestrationRead,
        "thread.list" => AuthScope::OrchestrationRead,
        "thread.search_messages" => AuthScope::OrchestrationRead,
        "thread.tool_output" => AuthScope::OrchestrationRead,
        "thread.native_child_work" => AuthScope::OrchestrationRead,
        "thread.get" => AuthScope::OrchestrationRead,
        "thread.subscribe" => AuthScope::OrchestrationRead,
        "thread.history_page" => AuthScope::OrchestrationRead,
        "thread.unsubscribe" => AuthScope::OrchestrationRead,
        "threads.subscribe" => AuthScope::OrchestrationRead,
        "approval_rules.list" => AuthScope::OrchestrationRead,
        "blob.read" => AuthScope::OrchestrationRead,
        "local_servers.subscribe" => AuthScope::OrchestrationRead,
        "preview.open_tunnel" | "preview.close_tunnel" => AuthScope::PreviewOperate,
        "preview.open"
        | "preview.list"
        | "preview.resize"
        | "preview.adjust"
        | "preview.close"
        | "preview.clear_profile"
        | "preview.report_profiles"
        | "preview.report_status"
        | "preview.subscribe"
        | "preview.unsubscribe" => AuthScope::PreviewOperate,
        "local_servers.unsubscribe" => AuthScope::OrchestrationRead,
        "agent.list_skills" => AuthScope::OrchestrationRead,
        "agent.probe" => AuthScope::OrchestrationRead,
        "agent_sessions.scan" => AuthScope::OrchestrationRead,
        "thread.worktree_occupants" => AuthScope::OrchestrationRead,
        "git.turn_diff" => AuthScope::OrchestrationRead,
        "git.pr_status" => AuthScope::OrchestrationRead,
        "git.status" => AuthScope::OrchestrationRead,
        "git.list_refs" => AuthScope::OrchestrationRead,
        "git.branch_merged" => AuthScope::OrchestrationRead,
        "git.diff_preview" => AuthScope::OrchestrationRead,
        "git.diff_file_contents" => AuthScope::OrchestrationRead,
        "git.branch_commits" => AuthScope::OrchestrationRead,
        "git.resolve_pull_request" => AuthScope::OrchestrationRead,
        "git.subscribe_status" => AuthScope::OrchestrationRead,
        "git.unsubscribe_status" => AuthScope::OrchestrationRead,
        "worktree.setup_subscribe" => AuthScope::OrchestrationRead,
        "git.project_identities" => AuthScope::OrchestrationRead,
        "git.lookup_repository" => AuthScope::OrchestrationRead,
        "git.clone_subscribe" => AuthScope::OrchestrationRead,

        "scheduledTasks.subscribe" => AuthScope::OrchestrationRead,
        "scheduledTasks.listWebhookDeliveries" => AuthScope::OrchestrationRead,
        "scheduledTasks.getWebhookDelivery" => AuthScope::OrchestrationRead,
        "automations.subscribe" => AuthScope::OrchestrationRead,
        "automations.listRuns" => AuthScope::OrchestrationRead,
        "workflows.subscribe" => AuthScope::OrchestrationRead,
        "workflows.counts" => AuthScope::OrchestrationRead,
        "workflows.get" => AuthScope::OrchestrationRead,
        "workflows.about" => AuthScope::OrchestrationRead,
        "workflows.getDefinition" => AuthScope::OrchestrationRead,
        "workflows.listDefinitions" => AuthScope::OrchestrationRead,
        "notifications.subscribe" => AuthScope::OrchestrationRead,
        "bots.subscribe" => AuthScope::OrchestrationRead,
        "bots.templates" => AuthScope::OrchestrationRead,
        "bots.readHome" => AuthScope::OrchestrationRead,
        "bots.chats.list" => AuthScope::OrchestrationRead,
        "bots.schedules.list" => AuthScope::OrchestrationRead,
        "bots.runs.list" => AuthScope::OrchestrationRead,
        "bots.items.list" => AuthScope::OrchestrationRead,
        "bots.items.show" => AuthScope::OrchestrationRead,
        "bots.eventTriggers.list" => AuthScope::OrchestrationRead,

        "telemetry.track" => AuthScope::OrchestrationOperate,
        "project.add" => AuthScope::OrchestrationOperate,
        "project.update" => AuthScope::OrchestrationOperate,
        "project.ensure_scratch" => AuthScope::OrchestrationOperate,
        "project.create_new" => AuthScope::OrchestrationOperate,
        "project.remove" => AuthScope::OrchestrationOperate,
        "thread.create" => AuthScope::OrchestrationOperate,
        "thread.retry_setup" => AuthScope::OrchestrationOperate,
        "thread.organize" => AuthScope::OrchestrationOperate,
        "thread.limit_recovery" => AuthScope::OrchestrationOperate,
        "thread.fork" => AuthScope::OrchestrationOperate,
        "thread.rename" => AuthScope::OrchestrationOperate,
        "thread.update_workspace" => AuthScope::OrchestrationOperate,
        "thread.generate_title" => AuthScope::OrchestrationOperate,
        "thread.suggest_prompt" => AuthScope::OrchestrationOperate,
        "thread.generate_branch_name" => AuthScope::OrchestrationOperate,
        "thread.update_model" => AuthScope::OrchestrationOperate,
        "thread.set_runtime_mode" => AuthScope::OrchestrationOperate,
        "thread.set_interaction_mode" => AuthScope::OrchestrationOperate,
        "thread.archive" => AuthScope::OrchestrationOperate,
        "thread.delete" => AuthScope::OrchestrationOperate,
        "turn.send" => AuthScope::OrchestrationOperate,
        "turn.queue_add" => AuthScope::OrchestrationOperate,
        "turn.steer" => AuthScope::OrchestrationOperate,
        "turn.queue_start" => AuthScope::OrchestrationOperate,
        "turn.queue_cancel" => AuthScope::OrchestrationOperate,
        "turn.queue_reorder" => AuthScope::OrchestrationOperate,
        "turn.queue_edit" => AuthScope::OrchestrationOperate,
        "turn.rollback" => AuthScope::OrchestrationOperate,
        "turn.interrupt" => AuthScope::OrchestrationOperate,
        "turn.force_stop" => AuthScope::OrchestrationOperate,
        "approval.respond" => AuthScope::OrchestrationOperate,
        "secret_request.respond" => AuthScope::OrchestrationOperate,
        "user_input.respond" => AuthScope::OrchestrationOperate,
        "attachment.create_upload" => AuthScope::OrchestrationOperate,
        "attachment.delete" => AuthScope::OrchestrationOperate,
        "attachment.persist_inline" => AuthScope::OrchestrationOperate,
        "attachment.create_asset_url" => AuthScope::OrchestrationOperate,
        "agent_sessions.import" => AuthScope::OrchestrationOperate,

        "scheduledTasks.upsert" => AuthScope::OrchestrationOperate,
        "scheduledTasks.setEnabled" => AuthScope::OrchestrationOperate,
        "scheduledTasks.delete" => AuthScope::OrchestrationOperate,
        "scheduledTasks.runNow" => AuthScope::OrchestrationOperate,
        "scheduledTasks.rotateWebhookToken" => AuthScope::OrchestrationOperate,
        "automations.upsert" => AuthScope::OrchestrationOperate,
        "automations.setEnabled" => AuthScope::OrchestrationOperate,
        "automations.delete" => AuthScope::OrchestrationOperate,
        "automations.runNow" => AuthScope::OrchestrationOperate,
        "workflows.answer" => AuthScope::OrchestrationOperate,
        "workflows.resume" => AuthScope::OrchestrationOperate,
        "workflows.cancel" => AuthScope::OrchestrationOperate,
        "workflows.saveDefinition" => AuthScope::OrchestrationOperate,
        "workflows.deleteDefinition" => AuthScope::OrchestrationOperate,
        "workflows.start" => AuthScope::OrchestrationOperate,
        "notifications.markRead" => AuthScope::OrchestrationOperate,
        "notifications.act" => AuthScope::OrchestrationOperate,
        "bots.create" => AuthScope::OrchestrationOperate,
        "bots.update" => AuthScope::OrchestrationOperate,
        "bots.setPaused" => AuthScope::OrchestrationOperate,
        "bots.delete" => AuthScope::OrchestrationOperate,
        "bots.writeHome" => AuthScope::OrchestrationOperate,
        "bots.chats.new" => AuthScope::OrchestrationOperate,
        "bots.schedules.upsert" => AuthScope::OrchestrationOperate,
        "bots.schedules.delete" => AuthScope::OrchestrationOperate,
        "bots.schedules.runNow" => AuthScope::OrchestrationOperate,
        "bots.runNow" => AuthScope::OrchestrationOperate,
        "bots.items.setStatus" => AuthScope::OrchestrationOperate,
        "bots.items.comment" => AuthScope::OrchestrationOperate,
        "bots.items.answer" => AuthScope::OrchestrationOperate,
        "bots.eventTriggers.upsert" => AuthScope::OrchestrationOperate,
        "bots.eventTriggers.delete" => AuthScope::OrchestrationOperate,
        "bots.eventTriggers.runNow" => AuthScope::OrchestrationOperate,

        "system.settings_set" => AuthScope::SettingsWrite,
        "system.ui_settings_set" => AuthScope::SettingsWrite,
        // Every client loads keybindings at startup. The sync it runs only normalises the
        // daemon's own keybindings file, so it stays readable to read-only clients.
        "system.keybindings_get" => AuthScope::OrchestrationRead,
        "system.keybindings_set" => AuthScope::SettingsWrite,
        "telemetry.set_consent" => AuthScope::SettingsWrite,
        "approval_rules.upsert" => AuthScope::SettingsWrite,
        "approval_rules.delete" => AuthScope::SettingsWrite,

        "agent.login.start" => AuthScope::ProvidersManage,
        "agent.login.status" => AuthScope::ProvidersManage,
        "agent.login.input" => AuthScope::ProvidersManage,
        "agent.login.cancel" => AuthScope::ProvidersManage,
        "agent.logout" => AuthScope::ProvidersManage,
        "agent.registry.search" => AuthScope::ProvidersManage,
        "agent.install.latest" => AuthScope::ProvidersManage,
        "agent.install.status" => AuthScope::ProvidersManage,
        "agent.install.start" => AuthScope::ProvidersManage,
        "agent.install.cancel" => AuthScope::ProvidersManage,
        "agent.install.remove" => AuthScope::ProvidersManage,

        "storage.cleanup_run" => AuthScope::EnvironmentMaintain,

        "system.env_health" => AuthScope::DiagnosticsRead,
        "system.background_status" => AuthScope::DiagnosticsRead,
        "system.host_resources" => AuthScope::DiagnosticsRead,

        "thread.merge_back" => AuthScope::SourceControlWrite,

        "pty.observe" => AuthScope::TerminalRead,
        "pty.list" => AuthScope::TerminalRead,
        "pty.subscribe_metadata" => AuthScope::TerminalRead,
        "pty.unsubscribe_metadata" => AuthScope::TerminalRead,

        "workspace.list_entries" => AuthScope::FilesystemRead,
        "workspace.read_file" => AuthScope::FilesystemRead,
        "workspace.search_entries" => AuthScope::FilesystemRead,
        "workspace.search_contents" => AuthScope::FilesystemRead,
        "workspace.list_ignored_files" => AuthScope::FilesystemRead,
        "workspace.get_metadata" => AuthScope::FilesystemRead,
        "workspace.list_folders" => AuthScope::FilesystemRead,
        "workspace.scan_folders" => AuthScope::FilesystemRead,
        "workspace.app_icon" => AuthScope::FilesystemRead,
        "workspace.find_favicon" => AuthScope::FilesystemRead,
        "filesystem.browse" => AuthScope::FilesystemRead,

        "git.create_ref" => AuthScope::SourceControlWrite,
        "git.switch_ref" => AuthScope::SourceControlWrite,
        "git.init" => AuthScope::SourceControlWrite,
        "git.pull" => AuthScope::SourceControlWrite,
        "git.worktree_create" => AuthScope::SourceControlWrite,
        "git.worktree_remove" => AuthScope::SourceControlWrite,
        "git.stage_hunk" => AuthScope::SourceControlWrite,
        "git.discard_file" => AuthScope::SourceControlWrite,
        "git.run_stacked_action" | "git.run_staged_action" => AuthScope::SourceControlWrite,
        "git.prepare_pull_request_thread" => AuthScope::SourceControlWrite,
        "worktree.setup_cancel" => AuthScope::SourceControlWrite,
        "git.publish_repository" => AuthScope::SourceControlWrite,
        "git.clone" => AuthScope::SourceControlWrite,
        "git.clone_cancel" => AuthScope::SourceControlWrite,
        "git.clone_retry" => AuthScope::SourceControlWrite,
        "gh.run" => AuthScope::SourceControlWrite,
        "thread.set_links" => AuthScope::SourceControlWrite,

        "pty.open" => AuthScope::TerminalOperate,
        "pty.attach" => AuthScope::TerminalOperate,
        "pty.detach" => AuthScope::TerminalOperate,
        "pty.write" => AuthScope::TerminalOperate,
        "pty.resize" => AuthScope::TerminalOperate,
        "pty.clear" => AuthScope::TerminalOperate,
        "pty.close" => AuthScope::TerminalOperate,
        "pty.credit" => AuthScope::TerminalOperate,

        "workspace.write_file" => AuthScope::FilesystemWrite,

        "peerLinks.names"
        | "peerLinks.subscribeThread"
        | "peerLinks.unsubscribeThread"
        | "peerLinks.threadHistoryPage"
        | "peerLinks.threadItem" => AuthScope::OrchestrationRead,
        "peerLinks.list" => AuthScope::AccessRead,
        "peerLinks.link"
        | "peerLinks.unlink"
        | "peerLinks.pairClient"
        | "peerLinks.pairLink"
        | "peerLinks.answerRequest" => AuthScope::AccessWrite,

        "auth.access_subscribe" => AuthScope::AccessRead,
        "auth.access_unsubscribe" => AuthScope::AccessRead,
        "exposure.get_state" => AuthScope::AccessRead,
        "exposure.advertised_endpoints" => AuthScope::AccessRead,
        "exposure.set_mode" => AuthScope::AccessWrite,
        "exposure.set_tailscale_serve" => AuthScope::AccessWrite,

        _ => AuthScope::OrchestrationOperate,
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthScope, format_scope_list, parse_scope_list, required_scope_for_method};

    #[test]
    fn scope_names_round_trip_through_parsing_and_json() {
        for scope in AuthScope::ALL {
            assert_eq!(AuthScope::parse(scope.as_str()), Some(scope));

            let serialized = match serde_json::to_string(&scope) {
                Ok(value) => value,
                Err(error) => panic!("failed to serialize {}: {}", scope.as_str(), error),
            };
            assert_eq!(serialized, format!("\"{}\"", scope.as_str()));

            let deserialized: AuthScope = match serde_json::from_str(&serialized) {
                Ok(value) => value,
                Err(error) => panic!("failed to deserialize {serialized}: {error}"),
            };
            assert_eq!(deserialized, scope);
        }
    }

    #[test]
    fn scope_parsing_rejects_unknown_values() {
        assert_eq!(AuthScope::parse("relay:read"), None);
        assert_eq!(AuthScope::parse("review:write"), None);
    }

    #[test]
    fn scope_lists_split_separators_and_sort_unique_known_scopes() {
        let scopes = parse_scope_list([
            "terminal:read orchestration:read",
            "orchestration:read,filesystem:write",
            "relay:read review:write unknown",
            "terminal:read",
        ]);

        assert_eq!(
            scopes,
            vec![
                AuthScope::OrchestrationRead,
                AuthScope::TerminalRead,
                AuthScope::FilesystemWrite,
            ]
        );
        assert_eq!(
            format_scope_list(&[
                AuthScope::TerminalRead,
                AuthScope::OrchestrationRead,
                AuthScope::OrchestrationRead,
            ]),
            "orchestration:read terminal:read"
        );
    }

    #[test]
    fn legacy_scope_membership_matches_the_contract_subset() {
        for scope in AuthScope::ALL {
            let expected = matches!(
                scope,
                AuthScope::OrchestrationRead
                    | AuthScope::OrchestrationOperate
                    | AuthScope::TerminalOperate
                    | AuthScope::AccessRead
                    | AuthScope::AccessWrite
            );
            assert_eq!(scope.is_legacy(), expected, "scope {}", scope.as_str());
        }
    }

    #[test]
    fn representative_methods_require_their_scope() {
        let cases = [
            ("thread.list", AuthScope::OrchestrationRead),
            ("turn.send", AuthScope::OrchestrationOperate),
            ("system.settings_set", AuthScope::SettingsWrite),
            ("system.keybindings_get", AuthScope::OrchestrationRead),
            ("filesystem.browse", AuthScope::FilesystemRead),
            ("workspace.app_icon", AuthScope::FilesystemRead),
            ("git.run_staged_action", AuthScope::SourceControlWrite),
            ("auth.access_subscribe", AuthScope::AccessRead),
            ("exposure.set_mode", AuthScope::AccessWrite),
            ("future.unknown_method", AuthScope::OrchestrationOperate),
            ("thread.suggest_prompt", AuthScope::OrchestrationOperate),
            ("notifications.act", AuthScope::OrchestrationOperate),
            ("pty.list", AuthScope::TerminalRead),
            ("pty.attach", AuthScope::TerminalOperate),
            ("pty.detach", AuthScope::TerminalOperate),
            ("pty.write", AuthScope::TerminalOperate),
        ];

        for (method, expected_scope) in cases {
            assert_eq!(
                required_scope_for_method(method),
                expected_scope,
                "method {method}"
            );
        }
    }
}
