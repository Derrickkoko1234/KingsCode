# UI parity: T3 RPC methods in KingsCode

KingsCode runs the T3 Code web UI against its own Rust daemon. `apps/web/src/client/kingsCodeAdapter.ts` answers the UI's RPC calls, and many T3 features have no daemon support yet.

**The rule: nothing reports success for work that wasn't done.** Every method has one status:

| Status          | Meaning                                                                                                                                                                                                                                                                          | Count |
| --------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----- |
| **wired**       | The adapter does the work, through the daemon or Tauri. It may cover only part of what T3's server does.                                                                                                                                                                         | 100   |
| **empty**       | Returns a schema-correct empty value because "there is nothing" is true. A subscription sends it once and stays open. Two background reports with no result (`server.reportClientActivity`, `pullRequests.invalidate`) are accepted, since KingsCode has nothing to do for them. | 30    |
| **unavailable** | Fails with "&lt;Feature&gt; isn't available in KingsCode yet." Used for actions, and for reads where an empty answer would be false (a diff, a search, a usage total).                                                                                                           | 127   |
| **stream-idle** | An event feed with nothing to report: it stays open and never emits.                                                                                                                                                                                                             | 4     |

Total: 261 methods (`WS_METHODS` and `ORCHESTRATION_V2_WS_METHODS`).

The empty, unavailable and idle tables are in `apps/web/src/client/kingsCodeUnsupported.ts`, with the feature name each error uses. `kingsCodeUnsupported.test.ts` fails if a method is in no table or in two, if the wired list differs from the adapter's `invokeRpcMethod` cases, or if an empty value doesn't match its contract schema. A method that is in no table fails as unavailable, or stays silent if it streams.

To wire a method: add its case to `invokeRpcMethod`, move it to `WIRED_RPC_METHODS`, and update its row here.

## Known gaps inside wired methods

This table is per method, so it doesn't show these:

- `orchestration.dispatchCommand`: unsupported command types fail loudly (`isn't available in KingsCode yet.`), while UI-local read watermarks (`thread.visit`, `thread.mark-unread`) stay quiet until a server store exists, `runtime-request.respond` and `thread.user-input.dismiss` support both approvals (`approval.respond`) and interactive question prompts (`user_input.respond`), `thread.runtime-mode.set` updates the thread's persisted approval mode (`thread.set_runtime_mode`), `thread.interaction-mode.set` updates the thread's persisted interaction mode (`thread.set_interaction_mode`, switching ACP/Claude into plan mode for turns and emitting `proposed_plan` items/artifacts), and `thread.metadata.update` applies `title` (`thread.rename`), `regenerateTitle` (`thread.generate_title`) and `limitRecovery` (`thread.limit_recovery`: the usage-limit banner's resume-at-reset and snooze-until-reset choices, with Wake now), rejecting other fields.
- `thread.fork` (`thread.fork` daemon RPC): copies the source thread's finished turns up to the chosen run or checkpoint (with their spilled outputs and attachments) into a new thread in the same workspace. Native Claude Code resumes the source session with `--fork-session` when the fork holds the whole conversation; other agents start a fresh session and receive the copied conversation with the first prompt. Side chats (`sideChat`) are created as ordinary visible forks, and `thread.merge_back` is not available.
- Sidebar filing commands (`thread.pin`, `thread.unpin`, `thread.pin.reorder`, `thread.active.reorder`, `thread.settle`, `thread.auto-settle`, `thread.unsettle`, `thread.auto-settle.set`, `thread.snooze`, `thread.unsnooze`) go to the `thread.organize` daemon RPC and persist on the thread row. Starting a new turn clears a settle or snooze. A thread stopped by a usage limit carries its reset time and recovery choice (`usageLimit` on the thread); the daemon resumes it after the reset (`message.dispatch` with `manualContinuationOfRunId` and no text sends "Continue where you left off."). Snoozes expire on the client clock (no server wake-up event). Thread tags (`thread.tag.set`) are still unavailable.
- `git.runStackedAction`: `commit`, `push`, `commit_push`, `create_pr` and `commit_push_pr` are wired (with optional `featureBranch`). The PR actions push the branch, then run `gh pr create` against the default branch with a title and description written by the Source Control writer model (falling back to `gh pr create --fill`), or return the PR the branch already has. A blank commit message is written like T3 does it: by the Source Control writer model (or the text generation model), in the Source Control writing style. The feature branch is still named `feat/<id>` rather than generated.
- `shell.openInEditor`: outside the Tauri app it succeeds without opening anything.
- KingsCode agent tools (the daemon's `kingscode` MCP server): a call to one of its tools (`mcp__kingscode__<tool>`, or an ACP agent's own wording of it) is shown as a `dynamic_tool` item, which the timeline presents with T3's tool names and summaries (`resolveT3McpToolDefinition` accepts the `kingscode` server) and, for `send_to_user`, as the agent's own words. `request_secret` is stored as a user-input request whose schema carries an `x-kingscode-secret` card; the adapter shows it as a `secret_request` item (`item-secret-<request id>`) that `secrets.answerRequest` answers. The `agentSecretRequests` feature turns that card on without the rest of `nativeAgentExtras`.
- Tool output images: the adapter shows a tool call that returned images as a `dynamic_tool` item (title, status and text output unchanged) whose `output` lists one image block per stored blob; calls without images stay `command_execution` items and a subagent's Task call stays a subagent card (its images are stored but not shown). A Claude `Read` (or ACP `read`) of an image file inside the workspace also sets `viewedImagePath`, which the timeline renders as a read of that workspace file; a read outside the workspace has no tool name, so the stored images show instead.

## Threads and orchestration

| Method                                    | Kind     | Status          | UI use                                                                                                                     |
| ----------------------------------------- | -------- | --------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `orchestration.dispatchCommand`           | mutation | **wired**       | Thread and message commands (create, rename, model-selection, archive, delete, send, stop, approvals, user input)          |
| `orchestration.launchThread`              | mutation | **wired**       | First message and optional attachments of a new thread (including managed worktrees)                                       |
| `orchestration.getThreadProjection`       | query    | **wired**       | Loading a thread before sending                                                                                            |
| `orchestration.subscribeShell`            | stream   | **wired**       | Sidebar projects and threads                                                                                               |
| `orchestration.subscribeThread`           | stream   | **wired**       | Thread timeline                                                                                                            |
| `orchestration.getTurnDiff`               | query    | **wired**       | Changes made by one turn                                                                                                   |
| `orchestration.getFullThreadDiff`         | query    | **wired**       | Changes made by the whole thread                                                                                           |
| `orchestration.searchThreads`             | query    | **wired**       | Message search in the sidebar, command palette and thread pickers (`thread.search_messages`)                               |
| `orchestration.searchThread`              | query    | **wired**       | Find in thread                                                                                                             |
| `orchestration.searchThreadStream`        | stream   | **wired**       | Find in thread, progressive results                                                                                        |
| `orchestration.getArchivedShellSnapshot`  | query    | **wired**       | Archived threads settings page and related-thread menu                                                                     |
| `orchestration.getThreadFamily`           | query    | **wired**       | Related threads (persisted forks/subagents plus synthetic provider-native subagent shells)                                 |
| `orchestration.getThreadTitles`           | query    | **empty**       | Titles for thread links                                                                                                    |
| `orchestration.getThreadLinkMetadata`     | query    | **unavailable** | Thread link details (only if the server advertises it). Fails as "Loading thread link details"                             |
| `orchestration.getWorktreeThreadIds`      | query    | **wired**       | Checking a worktree is unused before deleting it                                                                           |
| `orchestration.getOlderSettledThreads`    | query    | **empty**       | Older settled threads in the sidebar                                                                                       |
| `orchestration.getTurnItem`               | query    | **wired**       | Full content of a shortened timeline entry (`thread.tool_output` when spilled to blob)                                     |
| `orchestration.getWorkflowScript`         | query    | **unavailable** | Workflow script viewer. Fails as "Viewing workflow scripts"                                                                |
| `orchestration.getNativeChildWork`        | query    | **wired**       | Subagent inspector (`thread.native_child_work` reading Antigravity CLI transcripts)                                        |
| `orchestration.stopWorkflow`              | mutation | **unavailable** | Stop a thread's workflow. Fails as "Stopping workflows"                                                                    |
| `orchestration.forceStopThread`           | mutation | **wired**       | Force stop a stuck thread (`turn.force_stop`: SIGKILLs the thread's agent process groups and ends the turn as interrupted) |
| `orchestration.subscribeCommandOutput`    | stream   | **wired**       | Expanded command row output (live deltas + durable updates + final `running: false` frame)                                 |
| `orchestration.subscribePromptSuggestion` | stream   | **stream-idle** | Predicted next prompt in the composer                                                                                      |

## Providers

| Method                                     | Kind     | Status          | UI use                                                                                             |
| ------------------------------------------ | -------- | --------------- | -------------------------------------------------------------------------------------------------- |
| `provider.auth.start`                      | mutation | **wired**       | Provider sign-in                                                                                   |
| `provider.auth.respond`                    | mutation | **wired**       | Answering a sign-in prompt                                                                         |
| `provider.auth.cancel`                     | mutation | **wired**       | Cancelling sign-in                                                                                 |
| `provider.auth.logout`                     | mutation | **wired**       | Provider sign-out                                                                                  |
| `provider.auth.subscribe`                  | stream   | **wired**       | Sign-in progress                                                                                   |
| `provider.auth.complete`                   | mutation | **unavailable** | Finishing sign-in from a pasted code. Fails as "Finishing provider sign-in from a pasted code"     |
| `provider.auth.removeMethod`               | mutation | **unavailable** | Removing a saved sign-in method. Fails as "Removing a sign-in method"                              |
| `provider.chatgpt.reconnect-profile`       | mutation | **unavailable** | ChatGPT profile reconnect. Fails as "Reconnecting a ChatGPT profile"                               |
| `provider.chatgpt.import-profile`          | mutation | **unavailable** | ChatGPT profile import. Fails as "Importing a ChatGPT profile"                                     |
| `provider.chatgpt.handoff.subscribe`       | stream   | **unavailable** | ChatGPT sign-in handoff. Fails as "ChatGPT sign-in handoff"                                        |
| `provider.install.start`                   | mutation | **wired**       | Installing a provider                                                                              |
| `provider.install.cancel`                  | mutation | **wired**       | Cancelling an install                                                                              |
| `provider.install.remove`                  | mutation | **wired**       | Removing an install                                                                                |
| `provider.install.subscribe`               | stream   | **wired**       | Install progress                                                                                   |
| `provider.uploadFeedback`                  | mutation | **unavailable** | Sending feedback about a thread. Fails as "Sending feedback to the provider"                       |
| `provider.mcpSignIn.start`                 | mutation | **unavailable** | MCP server sign-in. Fails as "Signing in to MCP servers"                                           |
| `provider.mcpSignIn.complete`              | mutation | **unavailable** | MCP server sign-in. Fails as "Signing in to MCP servers"                                           |
| `provider.consumeResetCredit`              | mutation | **unavailable** | Using a usage reset credit. Fails as "Using usage reset credits"                                   |
| `server.refreshProviders`                  | mutation | **wired**       | Re-checking providers and models                                                                   |
| `server.updateProvider`                    | mutation | **unavailable** | Updating a provider CLI. Fails as "Updating providers"                                             |
| `server.getProviderRuntimeModeLimits`      | query    | **empty**       | Runtime modes a folder cannot use, in the composer                                                 |
| `server.listTextGeneratorModels`           | query    | **unavailable** | Models of a custom text generator (settings and pickers). Fails as "Custom text generation models" |
| `server.searchAcpRegistry`                 | query    | **unavailable** | Add provider: ACP registry search. Fails as "Searching the ACP registry"                           |
| `server.prepareAcpRegistryAgent`           | mutation | **unavailable** | Adding a registry agent. Fails as "Adding an ACP registry agent"                                   |
| `server.uninstallAcpRegistryManagedBinary` | mutation | **unavailable** | Uninstalling a registry agent. Fails as "Uninstalling an ACP registry agent"                       |
| `server.acceptAcpRegistryUrlAuth`          | mutation | **unavailable** | Registry agent sign-in. Fails as "ACP registry sign-in"                                            |
| `server.listAcpRegistrySessions`           | query    | **unavailable** | Agent session management. Fails as "Listing agent sessions"                                        |
| `server.importAcpRegistrySession`          | mutation | **unavailable** | Importing an agent session. Fails as "Importing agent sessions"                                    |
| `server.deleteAcpRegistrySession`          | mutation | **unavailable** | Deleting an agent session. Fails as "Deleting agent sessions"                                      |
| `server.listAcpRegistryProviders`          | query    | **unavailable** | Agent model providers. Fails as "Listing an agent's model providers"                               |
| `server.setAcpRegistryProvider`            | mutation | **unavailable** | Setting an agent model provider. Fails as "Setting an agent's model provider"                      |
| `server.disableAcpRegistryProvider`        | mutation | **unavailable** | Disabling an agent model provider. Fails as "Disabling an agent's model provider"                  |
| `server.logoutAcpRegistry`                 | mutation | **unavailable** | Signing out of a registry agent. Fails as "Signing out of an ACP agent"                            |

## Server, settings and diagnostics

| Method                               | Kind     | Status          | UI use                                                                     |
| ------------------------------------ | -------- | --------------- | -------------------------------------------------------------------------- |
| `server.getConfig`                   | query    | **wired**       | Server config on connect                                                   |
| `server.probe`                       | query    | **wired**       | Connection health check                                                    |
| `server.getSettings`                 | query    | **wired**       | Settings                                                                   |
| `server.updateSettings`              | mutation | **wired**       | Saving settings and provider instances                                     |
| `subscribeServerConfig`              | stream   | **wired**       | Live config, providers and settings                                        |
| `subscribeServerLifecycle`           | stream   | **wired**       | Welcome and ready events                                                   |
| `server.getNpmRelease`               | query    | **empty**       | Looking up a package release before an update                              |
| `server.updateServer`                | mutation | **unavailable** | Updating a host. Fails as "Updating the server"                            |
| `server.updateServerWithProgress`    | stream   | **unavailable** | Updating a host with progress. Fails as "Updating the server"              |
| `server.commitDesktopUpdate`         | mutation | **unavailable** | Applying a desktop update. Fails as "Installing desktop updates"           |
| `server.upsertKeybinding`            | mutation | **wired**       | Saving a keyboard shortcut (`system.keybindings_set`)                      |
| `server.removeKeybinding`            | mutation | **wired**       | Removing a keyboard shortcut (`system.keybindings_set`)                    |
| `server.runStorageCleanup`           | mutation | **unavailable** | Storage settings: run cleanup. Fails as "Storage cleanup"                  |
| `server.getStorageCleanupReport`     | stream   | **empty**       | Storage settings: last cleanup report                                      |
| `server.getDatabaseStorage`          | stream   | **empty**       | Database size notice                                                       |
| `server.reclaimDatabaseSpace`        | mutation | **unavailable** | Compacting the database. Fails as "Reclaiming database space"              |
| `server.checkSecretSource`           | query    | **unavailable** | Testing a secret reference. Fails as "Checking secret sources"             |
| `server.checkOtlpEndpoint`           | query    | **unavailable** | Testing a telemetry endpoint. Fails as "Telemetry export"                  |
| `server.prepareTriage`               | mutation | **unavailable** | Starting a triage thread. Fails as "Triage"                                |
| `server.getTraceDiagnostics`         | query    | **unavailable** | Diagnostics settings: traces. Fails as "Trace diagnostics"                 |
| `server.getProcessDiagnostics`       | query    | **unavailable** | Diagnostics settings: processes. Fails as "Process diagnostics"            |
| `server.getProcessResourceHistory`   | query    | **unavailable** | Diagnostics settings: process history. Fails as "Process resource history" |
| `server.getResourceTelemetryHistory` | query    | **unavailable** | Diagnostics settings: resource history. Fails as "Resource usage history"  |
| `server.retryResourceTelemetry`      | mutation | **unavailable** | Restarting resource monitoring. Fails as "Resource monitoring"             |
| `subscribeResourceTelemetry`         | stream   | **unavailable** | Live resource usage. Fails as "Resource monitoring"                        |
| `server.getHostResources`            | query    | **wired**       | Sidebar resource meters and picking the least busy machine                 |
| `server.signalProcess`               | mutation | **unavailable** | Stopping a process from diagnostics. Fails as "Stopping processes"         |
| `server.reportClientActivity`        | mutation | **empty**       | Background report of window activity                                       |

## Usage limits and cost

| Method                     | Kind     | Status          | UI use                                                      |
| -------------------------- | -------- | --------------- | ----------------------------------------------------------- |
| `server.getUsageSummary`   | query    | **unavailable** | Usage page. Fails as "Usage tracking"                       |
| `server.refreshUsageRates` | mutation | **unavailable** | Refreshing model prices. Fails as "Refreshing usage prices" |

## Projects, files and attachments

| Method                              | Kind     | Status          | UI use                                                                                                                                                                                                                                        |
| ----------------------------------- | -------- | --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `projects.mutate`                   | mutation | **wired**       | Add, rename and remove projects                                                                                                                                                                                                               |
| `projects.listEntries`              | query    | **wired**       | File tree                                                                                                                                                                                                                                     |
| `projects.listIgnoredFiles`         | query    | **wired**       | Ignored files listing inside workspace                                                                                                                                                                                                        |
| `projects.readFile`                 | query    | **wired**       | File viewer                                                                                                                                                                                                                                   |
| `projects.searchContents`           | query    | **wired**       | Content search                                                                                                                                                                                                                                |
| `projects.searchEntries`            | query    | **wired**       | File search and composer mentions                                                                                                                                                                                                             |
| `projects.writeFile`                | mutation | **wired**       | Saving a file or plan                                                                                                                                                                                                                         |
| `projects.ensureScratch`            | mutation | **wired**       | Starting without a project (`project.ensure_scratch`)                                                                                                                                                                                         |
| `projects.createNew`                | mutation | **wired**       | New empty project                                                                                                                                                                                                                             |
| `projects.createFromThread`         | mutation | **unavailable** | Project from a thread. Fails as "Creating a project from a thread"                                                                                                                                                                            |
| `shell.openInEditor`                | mutation | **wired**       | Open in editor                                                                                                                                                                                                                                |
| `filesystem.browse`                 | query    | **wired**       | Folder picker                                                                                                                                                                                                                                 |
| `filesystem.getMetadata`            | query    | **wired**       | Details for file links in messages                                                                                                                                                                                                            |
| `workspace.listFolders`             | query    | **empty**       | Project repositories (settings, thread details, diff panel)                                                                                                                                                                                   |
| `workspace.scanFolders`             | query    | **unavailable** | Suggested repositories in project settings. Fails as "Scanning a workspace for repositories"                                                                                                                                                  |
| `workspace.taskFolder`              | query    | **empty**       | A thread's task folder                                                                                                                                                                                                                        |
| `workspace.addTaskFolderRepository` | mutation | **unavailable** | Adding a repository to a task folder. Fails as "Adding a repository to a task folder"                                                                                                                                                         |
| `workspace.layoutCommands`          | query    | **empty**       | Worktree layout commands in project settings                                                                                                                                                                                                  |
| `workspace.approveLayoutCommands`   | mutation | **unavailable** | Approving those commands. Fails as "Approving worktree layout commands"                                                                                                                                                                       |
| `agentSessions.scan`                | query    | **wired**       | Onboarding and the sidebar project menu: workspaces where the Claude Code or Codex CLI recorded sessions (`agent_sessions.scan`)                                                                                                              |
| `agentSessions.import`              | mutation | **wired**       | Imports a project's CLI sessions as threads that resume the same session (`agent_sessions.import`)                                                                                                                                            |
| `assets.createUrl`                  | query    | **wired**       | URLs for attachments, workspace images and files, and tool output images (`tool-output-image`, resolved to the call's stored image blob; an unknown index fails as "Tool output image N was not found"). Other external assets are not loaded |
| `assets.persistChatAttachments`     | mutation | **wired**       | Saving message attachments                                                                                                                                                                                                                    |
| `attachments.createUploadUrl`       | mutation | **wired**       | Uploading attachments                                                                                                                                                                                                                         |
| `attachments.delete`                | mutation | **wired**       | Deleting uploads                                                                                                                                                                                                                              |
| `mcpApps.callTool`                  | mutation | **unavailable** | MCP app tool calls. Fails as "Running MCP app tools"                                                                                                                                                                                          |
| `mcpApps.toolInfo`                  | query    | **unavailable** | MCP app tool details. Fails as "Loading MCP app tool details"                                                                                                                                                                                 |
| `mcpApps.readResource`              | query    | **unavailable** | MCP app content. Fails as "Loading MCP app content"                                                                                                                                                                                           |
| `mcpApps.updateModelContext`        | mutation | **unavailable** | MCP app context for the agent. Fails as "Sharing MCP app context with the agent"                                                                                                                                                              |

## Source control

| Method                            | Kind     | Status          | UI use                                                           |
| --------------------------------- | -------- | --------------- | ---------------------------------------------------------------- |
| `server.discoverSourceControl`    | query    | **wired**       | Source control settings, publish and clone options               |
| `subscribeVcsStatus`              | stream   | **wired**       | Branch and changes in the thread view and diff panel             |
| `subscribeVcsBranch`              | stream   | **wired**       | Branch on sidebar rows                                           |
| `vcs.refreshStatus`               | mutation | **wired**       | Re-reading Git status                                            |
| `vcs.refreshBranch`               | mutation | **wired**       | Re-reading the branch                                            |
| `vcs.listRefs`                    | query    | **wired**       | Branch pickers                                                   |
| `vcs.pull`                        | mutation | **wired**       | Pull                                                             |
| `vcs.createWorktree`              | mutation | **wired**       | Create a worktree                                                |
| `vcs.removeWorktree`              | mutation | **wired**       | Remove a worktree                                                |
| `vcs.createRef`                   | mutation | **wired**       | Create a branch                                                  |
| `vcs.switchRef`                   | mutation | **wired**       | Switch branch                                                    |
| `vcs.init`                        | mutation | **wired**       | Initialize Git                                                   |
| `subscribeWorktreeSetup`          | stream   | **wired**       | Worktree setup progress                                          |
| `worktreeSetup.cancel`            | mutation | **wired**       | Cancel worktree setup                                            |
| `git.runStackedAction`            | stream   | **wired**       | Commit and push (PR creation remains unavailable)                |
| `git.resolvePullRequest`          | query    | **wired**       | Thread from a pull request: lookup                               |
| `git.preparePullRequestThread`    | mutation | **wired**       | Thread from a pull request: setup                                |
| `review.getBranchCommits`         | query    | **wired**       | Diff panel commit list                                           |
| `review.getDiffPreview`           | query    | **wired**       | Diff panel and change totals                                     |
| `review.getDiffFileContents`      | query    | **wired**       | Diff panel file contents                                         |
| `sourceControl.lookupRepository`  | query    | **wired**       | Clone dialog lookup                                              |
| `sourceControl.cloneRepository`   | mutation | **wired**       | Clone                                                            |
| `sourceControl.publishRepository` | mutation | **wired**       | Publish a repository                                             |
| `sourceControl.signInStart`       | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in"                  |
| `sourceControl.signInWait`        | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in"                  |
| `sourceControl.signInCancel`      | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in"                  |
| `sourceControl.appAccess`         | query    | **unavailable** | App access notice. Fails as "Checking source control app access" |
| `sourceControl.starred`           | query    | **unavailable** | Star prompt. Fails as "Checking repository stars"                |
| `sourceControl.star`              | mutation | **unavailable** | Star prompt. Fails as "Starring repositories"                    |
| `projectClone.start`              | mutation | **wired**       | Clone into a new project                                         |
| `projectClone.cancel`             | mutation | **wired**       | Cancel a clone                                                   |
| `projectClone.retry`              | mutation | **wired**       | Retry a clone                                                    |
| `subscribeProjectClones`          | stream   | **wired**       | Clones in progress                                               |

## Pull requests

| Method                                        | Kind     | Status          | UI use                                                                            |
| --------------------------------------------- | -------- | --------------- | --------------------------------------------------------------------------------- |
| `pullRequests.list`                           | query    | **empty**       | Pull requests page                                                                |
| `pullRequests.listStats`                      | query    | **empty**       | Diff sizes in the list                                                            |
| `pullRequests.filterOptions`                  | query    | **empty**       | List filters and references                                                       |
| `pullRequests.summary`                        | query    | **unavailable** | Pull request summary. Fails as "Viewing pull requests"                            |
| `pullRequests.routing`                        | query    | **unavailable** | Choosing which machine reads a pull request. Fails as "Viewing pull requests"     |
| `pullRequests.routingIdentity`                | query    | **unavailable** | Same, checking the account. Fails as "Viewing pull requests"                      |
| `pullRequests.stack`                          | query    | **empty**       | Stacked pull requests                                                             |
| `pullRequests.linkedThreads`                  | query    | **empty**       | Threads linked to a pull request                                                  |
| `pullRequests.detail`                         | query    | **unavailable** | Pull request panel. Fails as "Viewing pull requests"                              |
| `pullRequests.preview`                        | query    | **unavailable** | Hover card. Fails as "Viewing pull requests"                                      |
| `pullRequests.checks`                         | query    | **empty**       | Checks                                                                            |
| `pullRequests.activity`                       | query    | **unavailable** | Timeline. Fails as "Viewing pull request activity"                                |
| `pullRequests.reviewGuide`                    | query    | **unavailable** | Review guide. Fails as "Pull request review guides"                               |
| `pullRequests.generateReviewGuide`            | mutation | **unavailable** | Generate a review guide. Fails as "Pull request review guides"                    |
| `pullRequests.threadComments`                 | query    | **unavailable** | Review comments. Fails as "Viewing pull request comments"                         |
| `pullRequests.diffFileContents`               | query    | **unavailable** | File contents in a diff. Fails as "Viewing pull request diffs"                    |
| `pullRequests.filesViewed`                    | query    | **unavailable** | Viewed files. Fails as "Tracking viewed pull request files"                       |
| `pullRequests.changeBreakdown`                | query    | **unavailable** | Change breakdown. Fails as "Pull request change breakdowns"                       |
| `pullRequests.setFilesViewed`                 | mutation | **unavailable** | Mark files viewed. Fails as "Tracking viewed pull request files"                  |
| `pullRequests.runAction`                      | mutation | **unavailable** | Merge, close and other actions. Fails as "Pull request actions"                   |
| `pullRequests.update`                         | mutation | **unavailable** | Edit title or body. Fails as "Editing pull requests"                              |
| `pullRequests.comment`                        | mutation | **unavailable** | Comment. Fails as "Commenting on pull requests"                                   |
| `pullRequests.updateComment`                  | mutation | **unavailable** | Edit a comment. Fails as "Editing pull request comments"                          |
| `pullRequests.submitReview`                   | mutation | **unavailable** | Submit a review. Fails as "Submitting pull request reviews"                       |
| `pullRequests.replyToThread`                  | mutation | **unavailable** | Reply to a review thread. Fails as "Replying to pull request comments"            |
| `pullRequests.setThreadResolution`            | mutation | **unavailable** | Resolve a review thread. Fails as "Resolving pull request comments"               |
| `pullRequests.setReaction`                    | mutation | **unavailable** | React. Fails as "Reacting on pull requests"                                       |
| `pullRequests.invalidate`                     | mutation | **empty**       | Refresh (drops the server's cache)                                                |
| `pullRequests.reportState`                    | mutation | **unavailable** | Tell the server which state the client saw. Fails as "Syncing pull request state" |
| `pullRequests.subscribeRefreshes`             | stream   | **stream-idle** | Refresh signals                                                                   |
| `pullRequests.subscribeLinkedThreadRefreshes` | stream   | **stream-idle** | Linked thread refresh signals                                                     |
| `pullRequests.reviewerCandidates`             | query    | **unavailable** | Reviewer picker. Fails as "Listing pull request reviewers"                        |
| `pullRequests.requestReviewers`               | mutation | **unavailable** | Request reviewers. Fails as "Requesting pull request reviewers"                   |
| `pullRequests.labelCandidates`                | query    | **unavailable** | Label picker. Fails as "Listing pull request labels"                              |
| `pullRequests.setLabels`                      | mutation | **unavailable** | Change labels. Fails as "Editing pull request labels"                             |

## Issues

| Method                      | Kind     | Status          | UI use                                                                    |
| --------------------------- | -------- | --------------- | ------------------------------------------------------------------------- |
| `issues.list`               | query    | **empty**       | Issues page                                                               |
| `issues.detail`             | query    | **unavailable** | Issue panel. Fails as "Viewing issues"                                    |
| `issues.comments`           | query    | **unavailable** | Issue comments. Fails as "Viewing issue comments"                         |
| `issues.templates`          | query    | **unavailable** | New issue templates. Fails as "Loading issue templates"                   |
| `issues.candidates`         | query    | **unavailable** | Label and assignee pickers. Fails as "Listing issue labels and assignees" |
| `issues.create`             | mutation | **unavailable** | Create an issue. Fails as "Creating issues"                               |
| `issues.comment`            | mutation | **unavailable** | Comment. Fails as "Commenting on issues"                                  |
| `issues.update`             | mutation | **unavailable** | Edit an issue. Fails as "Editing issues"                                  |
| `issues.setState`           | mutation | **unavailable** | Close or reopen. Fails as "Opening and closing issues"                    |
| `issues.react`              | mutation | **unavailable** | React. Fails as "Reacting on issues"                                      |
| `issues.linkedThreads`      | query    | **empty**       | Threads linked to an issue                                                |
| `issueTrackers.list`        | query    | **empty**       | Issue tracker settings                                                    |
| `issueTrackers.connect`     | mutation | **unavailable** | Connect a tracker. Fails as "Connecting issue trackers"                   |
| `issueTrackers.bindProject` | mutation | **unavailable** | Bind a tracker to a project. Fails as "Connecting issue trackers"         |

## Terminals

| Method                      | Kind     | Status    | UI use                    |
| --------------------------- | -------- | --------- | ------------------------- |
| `terminal.open`             | mutation | **wired** | Open a terminal           |
| `terminal.attach`           | stream   | **wired** | Terminal output           |
| `terminal.observe`          | stream   | **wired** | Read-only terminal output |
| `terminal.write`            | mutation | **wired** | Terminal input            |
| `terminal.resize`           | mutation | **wired** | Terminal size             |
| `terminal.clear`            | mutation | **wired** | Clear                     |
| `terminal.close`            | mutation | **wired** | Close                     |
| `subscribeTerminalMetadata` | stream   | **wired** | List of running terminals |

## Previews and devices

| Method                            | Kind     | Status          | UI use                                                                                                              |
| --------------------------------- | -------- | --------------- | ------------------------------------------------------------------------------------------------------------------- |
| `preview.open`                    | mutation | **wired**       | Open a browser preview tab (in-memory per-thread registry in `kingsCodePreview.ts`, backed by Tauri child webviews) |
| `preview.resize`                  | mutation | **wired**       | Update preview viewport setting                                                                                     |
| `preview.adjust`                  | mutation | **wired**       | Update preview zoom/appearance                                                                                      |
| `preview.close`                   | mutation | **wired**       | Close one preview tab or all tabs for a thread                                                                      |
| `preview.list`                    | query    | **wired**       | A thread's open previews                                                                                            |
| `preview.clearProfile`            | mutation | **wired**       | Clear a preview profile's cookies and cache via Tauri `preview_clear_browsing_data`                                 |
| `preview.reportProfiles`          | mutation | **wired**       | Record browser profiles reported on load                                                                            |
| `preview.reportStatus`            | mutation | **wired**       | Report preview navigation/load status from the Tauri webview host                                                   |
| `preview.stopLocalServer`         | mutation | **unavailable** | Stop a local server. Fails as "Stopping local servers"                                                              |
| `subscribePreviewEvents`          | stream   | **wired**       | Preview tab lifecycle and navigation events                                                                         |
| `subscribeDiscoveredLocalServers` | stream   | **wired**       | Detected local dev servers attributed to threads (`crates/daemon/src/local_servers.rs`, `local_servers.subscribe`)  |
| `device.configure`                | mutation | **unavailable** | Device setup. Fails as "Device support"                                                                             |
| `device.list`                     | query    | **unavailable** | Device panel and settings. Fails as "Device support"                                                                |
| `device.testHost`                 | mutation | **unavailable** | Test a device host. Fails as "Device support"                                                                       |
| `device.easAccount`               | query    | **unavailable** | Expo account check. Fails as "Device support"                                                                       |
| `device.simlockIdentity`          | query    | **unavailable** | Simlock identity check. Fails as "Device support"                                                                   |
| `device.open`                     | mutation | **unavailable** | Open a device. Fails as "Device support"                                                                            |
| `device.close`                    | mutation | **unavailable** | Close a device view. Fails as "Device support"                                                                      |
| `device.shutdown`                 | mutation | **unavailable** | Shut down a device. Fails as "Device support"                                                                       |
| `device.detail`                   | query    | **unavailable** | Device detail. Fails as "Device support"                                                                            |
| `device.action`                   | mutation | **unavailable** | Device controls. Fails as "Device support"                                                                          |
| `subscribeDeviceState`            | stream   | **empty**       | Device state                                                                                                        |

## Linked environments, remote access and cloud

| Method                        | Kind     | Status          | UI use                                                                                    |
| ----------------------------- | -------- | --------------- | ----------------------------------------------------------------------------------------- |
| `subscribeAuthAccess`         | stream   | **empty**       | Connections settings: pairing links and clients                                           |
| `peerLinks.list`              | query    | **wired**       | Lists directional links with health and expiry in Connections                             |
| `peerLinks.names`             | query    | **wired**       | Supplies unexpired link names to thread readers                                           |
| `peerLinks.link`              | mutation | **wired**       | Links a peer with its one-use code, pins its public key, and verifies candidate addresses |
| `peerLinks.unlink`            | mutation | **wired**       | Removes the link and reports whether the session ended on the peer                        |
| `peerLinks.answerRequest`     | mutation | **wired**       | Answers an agent’s link request and records its outcome in the timeline                   |
| `peerLinks.subscribeThread`   | stream   | **wired**       | Projects the initial linked thread snapshot and subsequent live updates                   |
| `peerLinks.threadHistoryPage` | query    | **wired**       | Projects older turns and merges them into the linked view                                 |
| `peerLinks.threadItem`        | query    | **wired**       | Projects one item and hydrates spilled text output                                        |
| `peerLinks.pairClient`        | mutation | **wired**       | Requests a direct client pairing credential through an eligible link                      |
| `peerLinks.pairLink`          | mutation | **wired**       | Requests a peer-link pairing credential through an eligible link                          |
| `guestShare.create`           | mutation | **unavailable** | Guest share link. Fails as "Guest sharing"                                                |
| `cloud.getRelayClientStatus`  | query    | **unavailable** | Relay check while linking to the cloud. Fails as "Remote access through the cloud relay"  |
| `cloud.installRelayClient`    | stream   | **unavailable** | Relay install. Fails as "Installing the cloud relay client"                               |

Linked environments use the KingsCode peer-link protocol version 1 and appear when enabled in Labs. On the issuing environment, open **Sharing & access → Authorized clients → Pair peer** and choose the access level, project scope, and workspace policy. Paste its code into **Link environment** on the consuming environment. The automatic mint grants access to all registered projects with worktree-only execution and delegated pairing disabled. Delegated pairing requires explicit permission on a full-access, all-project link with local and worktree execution allowed.

Use a verified HTTPS endpoint or an explicitly entered loopback URL, such as an SSH forward on the consuming machine. Linked views support timeline text and tool text, with attachments and images outside this phase. The peer transport connects KingsCode daemons. Threads created with a worktree-only grant retain that workspace requirement for follow-up turns.

Each daemon persists its Ed25519 identity locally. Pairing pins the peer’s public key. Before sending a bearer token to any origin, the consuming daemon requires a fresh signed proof from that origin bound to the requested Host and environment ID. Reverse proxies must preserve the requested Host for peer links. Older links without a pinned key must be linked again.

## Workflows, scheduled tasks and agent requests

| Method                                 | Kind     | Status          | UI use                                                                                                                                                                                                                                                                                                                  |
| -------------------------------------- | -------- | --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `workflows.subscribe`                  | stream   | **wired**       | Workflows page. The snapshot comes from `workflow_runs`, then a change event per update (`crates/daemon/src/automation_rpc.rs`)                                                                                                                                                                                         |
| `workflows.counts`                     | stream   | **wired**       | Workflow counts: paused runs plus open questions as "needs you"                                                                                                                                                                                                                                                         |
| `workflows.get`                        | query    | **wired**       | One workflow run with its steps and thread references                                                                                                                                                                                                                                                                   |
| `workflows.about`                      | query    | **wired**       | Runs and open questions about a thread                                                                                                                                                                                                                                                                                  |
| `workflows.answer`                     | mutation | **wired**       | Answer a workflow question; the run goes on                                                                                                                                                                                                                                                                             |
| `workflows.resume`                     | mutation | **wired**       | Resume a paused run                                                                                                                                                                                                                                                                                                     |
| `workflows.cancel`                     | mutation | **wired**       | Cancel a run                                                                                                                                                                                                                                                                                                            |
| `workflows.getDefinition`              | query    | **wired**       | Workflow editor: the files in `<data dir>/workflows`                                                                                                                                                                                                                                                                    |
| `workflows.saveDefinition`             | mutation | **wired**       | Save a workflow file (JSON definitions)                                                                                                                                                                                                                                                                                 |
| `workflows.deleteDefinition`           | mutation | **wired**       | Delete a workflow file                                                                                                                                                                                                                                                                                                  |
| `scheduledTasks.subscribe`             | stream   | **wired**       | Scheduled tasks settings and thread automations                                                                                                                                                                                                                                                                         |
| `scheduledTasks.upsert`                | mutation | **wired**       | Create or edit a task                                                                                                                                                                                                                                                                                                   |
| `scheduledTasks.setEnabled`            | mutation | **wired**       | Enable or disable                                                                                                                                                                                                                                                                                                       |
| `scheduledTasks.delete`                | mutation | **wired**       | Delete                                                                                                                                                                                                                                                                                                                  |
| `scheduledTasks.runNow`                | mutation | **wired**       | Run now: claims the next occurrence and starts it                                                                                                                                                                                                                                                                       |
| `scheduledTasks.rotateWebhookToken`    | mutation | **unavailable** | Rotate a webhook token. Fails as "Scheduled task webhooks" until webhook intake exists                                                                                                                                                                                                                                  |
| `scheduledTasks.listWebhookDeliveries` | query    | **wired**       | Webhook delivery list (empty until webhook intake exists)                                                                                                                                                                                                                                                               |
| `scheduledTasks.getWebhookDelivery`    | query    | **wired**       | One webhook delivery by id                                                                                                                                                                                                                                                                                              |
| `secrets.answerRequest`                | mutation | **wired**       | Answer a secret card from an agent's `request_secret` tool (KingsCode MCP server). `save` and `decline` go to the daemon's `secret_request.respond`; the value reaches only the waiting tool call, which writes it to an owner-only file. A `reference` answer (secret providers) fails as "secret provider unreadable" |
| `agentFeedback.answerRequest`          | mutation | **unavailable** | Answer an agent's feedback request. Fails as "Answering agent feedback requests"                                                                                                                                                                                                                                        |
