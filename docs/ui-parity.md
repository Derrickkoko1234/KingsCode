# UI parity: T3 RPC methods in KingsCode

KingsCode runs the T3 Code web UI against its own Rust daemon. `apps/web/src/client/kingsCodeAdapter.ts` answers the UI's RPC calls, and many T3 features have no daemon support yet.

**The rule: nothing reports success for work that wasn't done.** Every method has one status:

| Status | Meaning | Count |
| --- | --- | --- |
| **wired** | The adapter does the work, through the daemon or Tauri. It may cover only part of what T3's server does. | 22 |
| **empty** | Returns a schema-correct empty value because "there is nothing" is true. A subscription sends it once and stays open. Three background reports with no result (`server.reportClientActivity`, `preview.reportProfiles`, `pullRequests.invalidate`) are accepted, since KingsCode has nothing to do for them. | 39 |
| **unavailable** | Fails with "&lt;Feature&gt; isn't available in KingsCode yet." Used for actions, and for reads where an empty answer would be false (a diff, a search, a usage total). | 194 |
| **stream-idle** | An event feed with nothing to report: it stays open and never emits. | 6 |

Total: 261 methods (`WS_METHODS` and `ORCHESTRATION_V2_WS_METHODS`).

The empty, unavailable and idle tables are in `apps/web/src/client/kingsCodeUnsupported.ts`, with the feature name each error uses. `kingsCodeUnsupported.test.ts` fails if a method is in no table or in two, if the wired list differs from the adapter's `invokeRpcMethod` cases, or if an empty value doesn't match its contract schema. A method that is in no table fails as unavailable, or stays silent if it streams.

To wire a method: add its case to `invokeRpcMethod`, move it to `WIRED_RPC_METHODS`, and update its row here.

## Known gaps inside wired methods

This table is per method, so it doesn't show these:

- `orchestration.dispatchCommand`: command types the adapter doesn't handle still return success without doing anything, and `thread.metadata.update` applies only the title.
- `orchestration.launchThread` and `message.dispatch` send the message text, not its attachments.
- `shell.openInEditor`: outside the Tauri app it succeeds without opening anything.

## Threads and orchestration

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `orchestration.dispatchCommand` | mutation | **wired** | Thread and message commands (create, rename, archive, delete, send, stop, approvals) |
| `orchestration.launchThread` | mutation | **wired** | First message of a new thread |
| `orchestration.getThreadProjection` | query | **wired** | Loading a thread before sending |
| `orchestration.subscribeShell` | stream | **wired** | Sidebar projects and threads |
| `orchestration.subscribeThread` | stream | **wired** | Thread timeline |
| `orchestration.getTurnDiff` | query | **unavailable** | Changes made by one turn. Fails as "Viewing a turn's changes" |
| `orchestration.getFullThreadDiff` | query | **unavailable** | Changes made by the whole thread. Fails as "Viewing a thread's changes" |
| `orchestration.searchThreads` | query | **unavailable** | Message search in the sidebar, command palette and thread pickers. Fails as "Searching thread messages" |
| `orchestration.searchThread` | query | **unavailable** | Find in thread. Fails as "Searching within a thread" |
| `orchestration.searchThreadStream` | stream | **unavailable** | Find in thread, progressive results. Fails as "Searching within a thread" |
| `orchestration.getArchivedShellSnapshot` | query | **unavailable** | Archived threads settings page and related-thread menu. Fails as "Listing archived threads" |
| `orchestration.getThreadFamily` | query | **unavailable** | Related threads when deleting (only if the server advertises thread families). Fails as "Loading related threads" |
| `orchestration.getThreadTitles` | query | **empty** | Titles for thread links |
| `orchestration.getThreadLinkMetadata` | query | **unavailable** | Thread link details (only if the server advertises it). Fails as "Loading thread link details" |
| `orchestration.getWorktreeThreadIds` | query | **unavailable** | Checking a worktree is unused before deleting it. Fails as "Checking which threads use a worktree" |
| `orchestration.getOlderSettledThreads` | query | **empty** | Older settled threads in the sidebar |
| `orchestration.getTurnItem` | query | **unavailable** | Full content of a shortened timeline entry. Fails as "Loading the full timeline entry" |
| `orchestration.getWorkflowScript` | query | **unavailable** | Workflow script viewer. Fails as "Viewing workflow scripts" |
| `orchestration.getNativeChildWork` | query | **unavailable** | Subagent inspector. Fails as "Viewing subagent activity" |
| `orchestration.stopWorkflow` | mutation | **unavailable** | Stop a thread's workflow. Fails as "Stopping workflows" |
| `orchestration.forceStopThread` | mutation | **unavailable** | Force stop a stuck thread. Fails as "Force-stopping a thread" |
| `orchestration.subscribeCommandOutput` | stream | **unavailable** | Expanded command row output. Fails as "Viewing live command output" |
| `orchestration.subscribePromptSuggestion` | stream | **stream-idle** | Predicted next prompt in the composer |

## Providers

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `provider.auth.start` | mutation | **wired** | Provider sign-in |
| `provider.auth.respond` | mutation | **wired** | Answering a sign-in prompt |
| `provider.auth.cancel` | mutation | **wired** | Cancelling sign-in |
| `provider.auth.logout` | mutation | **wired** | Provider sign-out |
| `provider.auth.subscribe` | stream | **wired** | Sign-in progress |
| `provider.auth.complete` | mutation | **unavailable** | Finishing sign-in from a pasted code. Fails as "Finishing provider sign-in from a pasted code" |
| `provider.auth.removeMethod` | mutation | **unavailable** | Removing a saved sign-in method. Fails as "Removing a sign-in method" |
| `provider.chatgpt.reconnect-profile` | mutation | **unavailable** | ChatGPT profile reconnect. Fails as "Reconnecting a ChatGPT profile" |
| `provider.chatgpt.import-profile` | mutation | **unavailable** | ChatGPT profile import. Fails as "Importing a ChatGPT profile" |
| `provider.chatgpt.handoff.subscribe` | stream | **unavailable** | ChatGPT sign-in handoff. Fails as "ChatGPT sign-in handoff" |
| `provider.install.start` | mutation | **unavailable** | Installing a provider. Fails as "Installing providers" |
| `provider.install.cancel` | mutation | **unavailable** | Cancelling an install. Fails as "Cancelling a provider install" |
| `provider.install.remove` | mutation | **unavailable** | Removing an install. Fails as "Removing a provider install" |
| `provider.install.subscribe` | stream | **stream-idle** | Install progress |
| `provider.uploadFeedback` | mutation | **unavailable** | Sending feedback about a thread. Fails as "Sending feedback to the provider" |
| `provider.mcpSignIn.start` | mutation | **unavailable** | MCP server sign-in. Fails as "Signing in to MCP servers" |
| `provider.mcpSignIn.complete` | mutation | **unavailable** | MCP server sign-in. Fails as "Signing in to MCP servers" |
| `provider.consumeResetCredit` | mutation | **unavailable** | Using a usage reset credit. Fails as "Using usage reset credits" |
| `server.refreshProviders` | mutation | **wired** | Re-checking providers and models |
| `server.updateProvider` | mutation | **unavailable** | Updating a provider CLI. Fails as "Updating providers" |
| `server.getProviderRuntimeModeLimits` | query | **empty** | Runtime modes a folder cannot use, in the composer |
| `server.listTextGeneratorModels` | query | **unavailable** | Models of a custom text generator (settings and pickers). Fails as "Custom text generation models" |
| `server.searchAcpRegistry` | query | **unavailable** | Add provider: ACP registry search. Fails as "Searching the ACP registry" |
| `server.prepareAcpRegistryAgent` | mutation | **unavailable** | Adding a registry agent. Fails as "Adding an ACP registry agent" |
| `server.uninstallAcpRegistryManagedBinary` | mutation | **unavailable** | Uninstalling a registry agent. Fails as "Uninstalling an ACP registry agent" |
| `server.acceptAcpRegistryUrlAuth` | mutation | **unavailable** | Registry agent sign-in. Fails as "ACP registry sign-in" |
| `server.listAcpRegistrySessions` | query | **unavailable** | Agent session management. Fails as "Listing agent sessions" |
| `server.importAcpRegistrySession` | mutation | **unavailable** | Importing an agent session. Fails as "Importing agent sessions" |
| `server.deleteAcpRegistrySession` | mutation | **unavailable** | Deleting an agent session. Fails as "Deleting agent sessions" |
| `server.listAcpRegistryProviders` | query | **unavailable** | Agent model providers. Fails as "Listing an agent's model providers" |
| `server.setAcpRegistryProvider` | mutation | **unavailable** | Setting an agent model provider. Fails as "Setting an agent's model provider" |
| `server.disableAcpRegistryProvider` | mutation | **unavailable** | Disabling an agent model provider. Fails as "Disabling an agent's model provider" |
| `server.logoutAcpRegistry` | mutation | **unavailable** | Signing out of a registry agent. Fails as "Signing out of an ACP agent" |

## Server, settings and diagnostics

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `server.getConfig` | query | **wired** | Server config on connect |
| `server.probe` | query | **wired** | Connection health check |
| `server.getSettings` | query | **wired** | Settings |
| `server.updateSettings` | mutation | **wired** | Saving settings and provider instances |
| `subscribeServerConfig` | stream | **wired** | Live config, providers and settings |
| `subscribeServerLifecycle` | stream | **wired** | Welcome and ready events |
| `server.getNpmRelease` | query | **empty** | Looking up a package release before an update |
| `server.updateServer` | mutation | **unavailable** | Updating a host. Fails as "Updating the server" |
| `server.updateServerWithProgress` | stream | **unavailable** | Updating a host with progress. Fails as "Updating the server" |
| `server.commitDesktopUpdate` | mutation | **unavailable** | Applying a desktop update. Fails as "Installing desktop updates" |
| `server.upsertKeybinding` | mutation | **unavailable** | Saving a keyboard shortcut. Fails as "Saving keyboard shortcuts" |
| `server.removeKeybinding` | mutation | **unavailable** | Removing a keyboard shortcut. Fails as "Removing keyboard shortcuts" |
| `server.runStorageCleanup` | mutation | **unavailable** | Storage settings: run cleanup. Fails as "Storage cleanup" |
| `server.getStorageCleanupReport` | stream | **empty** | Storage settings: last cleanup report |
| `server.getDatabaseStorage` | stream | **empty** | Database size notice |
| `server.reclaimDatabaseSpace` | mutation | **unavailable** | Compacting the database. Fails as "Reclaiming database space" |
| `server.checkSecretSource` | query | **unavailable** | Testing a secret reference. Fails as "Checking secret sources" |
| `server.checkOtlpEndpoint` | query | **unavailable** | Testing a telemetry endpoint. Fails as "Telemetry export" |
| `server.prepareTriage` | mutation | **unavailable** | Starting a triage thread. Fails as "Triage" |
| `server.getTraceDiagnostics` | query | **unavailable** | Diagnostics settings: traces. Fails as "Trace diagnostics" |
| `server.getProcessDiagnostics` | query | **unavailable** | Diagnostics settings: processes. Fails as "Process diagnostics" |
| `server.getProcessResourceHistory` | query | **unavailable** | Diagnostics settings: process history. Fails as "Process resource history" |
| `server.getResourceTelemetryHistory` | query | **unavailable** | Diagnostics settings: resource history. Fails as "Resource usage history" |
| `server.retryResourceTelemetry` | mutation | **unavailable** | Restarting resource monitoring. Fails as "Resource monitoring" |
| `subscribeResourceTelemetry` | stream | **unavailable** | Live resource usage. Fails as "Resource monitoring" |
| `server.getHostResources` | query | **unavailable** | Picking the least busy machine. Fails as "Host resource monitoring" |
| `server.signalProcess` | mutation | **unavailable** | Stopping a process from diagnostics. Fails as "Stopping processes" |
| `server.reportClientActivity` | mutation | **empty** | Background report of window activity |

## Usage limits and cost

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `server.getUsageSummary` | query | **unavailable** | Usage page. Fails as "Usage tracking" |
| `server.refreshUsageRates` | mutation | **unavailable** | Refreshing model prices. Fails as "Refreshing usage prices" |

## Projects, files and attachments

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `projects.mutate` | mutation | **wired** | Add, rename and remove projects |
| `projects.listEntries` | query | **wired** | File tree |
| `projects.listIgnoredFiles` | query | **empty** | Ignored files when adding a project to another machine |
| `projects.readFile` | query | **unavailable** | File viewer. Fails as "Reading project files" |
| `projects.searchContents` | query | **empty** | Content search |
| `projects.searchEntries` | query | **empty** | File search and composer mentions |
| `projects.writeFile` | mutation | **unavailable** | Saving a file or plan. Fails as "Saving project files" |
| `projects.ensureScratch` | mutation | **unavailable** | Starting without a project. Fails as "Starting without a project" |
| `projects.createNew` | mutation | **unavailable** | New empty project. Fails as "Creating a new project" |
| `projects.createFromThread` | mutation | **unavailable** | Project from a thread. Fails as "Creating a project from a thread" |
| `shell.openInEditor` | mutation | **wired** | Open in editor |
| `filesystem.browse` | query | **wired** | Folder picker |
| `filesystem.getMetadata` | query | **unavailable** | Details for file links in messages. Fails as "Reading file details" |
| `workspace.listFolders` | query | **empty** | Project repositories (settings, thread details, diff panel) |
| `workspace.scanFolders` | query | **unavailable** | Suggested repositories in project settings. Fails as "Scanning a workspace for repositories" |
| `workspace.taskFolder` | query | **empty** | A thread's task folder |
| `workspace.addTaskFolderRepository` | mutation | **unavailable** | Adding a repository to a task folder. Fails as "Adding a repository to a task folder" |
| `workspace.layoutCommands` | query | **empty** | Worktree layout commands in project settings |
| `workspace.approveLayoutCommands` | mutation | **unavailable** | Approving those commands. Fails as "Approving worktree layout commands" |
| `agentSessions.scan` | query | **empty** | Onboarding: projects found in past agent sessions |
| `agentSessions.import` | mutation | **unavailable** | Onboarding: importing those sessions. Fails as "Importing agent sessions" |
| `assets.createUrl` | query | **unavailable** | URLs for images, favicons and files. Fails as "Loading images and files from the project" |
| `assets.persistChatAttachments` | mutation | **unavailable** | Saving message attachments. Fails as "Sending attachments" |
| `attachments.createUploadUrl` | mutation | **unavailable** | Uploading attachments. Fails as "Uploading attachments" |
| `attachments.delete` | mutation | **unavailable** | Deleting uploads. Fails as "Deleting attachments" |
| `mcpApps.callTool` | mutation | **unavailable** | MCP app tool calls. Fails as "Running MCP app tools" |
| `mcpApps.toolInfo` | query | **unavailable** | MCP app tool details. Fails as "Loading MCP app tool details" |
| `mcpApps.readResource` | query | **unavailable** | MCP app content. Fails as "Loading MCP app content" |
| `mcpApps.updateModelContext` | mutation | **unavailable** | MCP app context for the agent. Fails as "Sharing MCP app context with the agent" |

## Source control

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `server.discoverSourceControl` | query | **empty** | Source control settings, publish and clone options |
| `subscribeVcsStatus` | stream | **unavailable** | Branch and changes in the thread view and diff panel. Fails as "Git status" |
| `subscribeVcsBranch` | stream | **unavailable** | Branch on sidebar rows. Fails as "Git status" |
| `vcs.refreshStatus` | mutation | **unavailable** | Re-reading Git status. Fails as "Git status" |
| `vcs.refreshBranch` | mutation | **unavailable** | Re-reading the branch. Fails as "Git status" |
| `vcs.listRefs` | query | **wired** | Branch pickers |
| `vcs.pull` | mutation | **unavailable** | Pull. Fails as "Pulling changes" |
| `vcs.createWorktree` | mutation | **unavailable** | Create a worktree. Fails as "Creating worktrees" |
| `vcs.removeWorktree` | mutation | **unavailable** | Remove a worktree. Fails as "Removing worktrees" |
| `vcs.createRef` | mutation | **unavailable** | Create a branch. Fails as "Creating branches" |
| `vcs.switchRef` | mutation | **unavailable** | Switch branch. Fails as "Switching branches" |
| `vcs.init` | mutation | **unavailable** | Initialize Git. Fails as "Initializing Git" |
| `subscribeWorktreeSetup` | stream | **stream-idle** | Worktree setup progress |
| `worktreeSetup.cancel` | mutation | **unavailable** | Cancel worktree setup. Fails as "Cancelling worktree setup" |
| `git.runStackedAction` | stream | **unavailable** | Commit, push and open a pull request. Fails as "Committing, pushing and opening pull requests" |
| `git.resolvePullRequest` | query | **unavailable** | Thread from a pull request: lookup. Fails as "Looking up pull requests" |
| `git.preparePullRequestThread` | mutation | **unavailable** | Thread from a pull request: setup. Fails as "Starting a thread from a pull request" |
| `review.getBranchCommits` | query | **unavailable** | Diff panel commit list. Fails as "Listing branch commits" |
| `review.getDiffPreview` | query | **unavailable** | Diff panel and change totals. Fails as "Viewing diffs" |
| `review.getDiffFileContents` | query | **unavailable** | Diff panel file contents. Fails as "Viewing diffs" |
| `sourceControl.lookupRepository` | query | **unavailable** | Clone dialog lookup. Fails as "Looking up repositories" |
| `sourceControl.cloneRepository` | mutation | **unavailable** | Clone. Fails as "Cloning repositories" |
| `sourceControl.publishRepository` | mutation | **unavailable** | Publish a repository. Fails as "Publishing repositories" |
| `sourceControl.signInStart` | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in" |
| `sourceControl.signInWait` | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in" |
| `sourceControl.signInCancel` | mutation | **unavailable** | Host sign-in. Fails as "Source control sign-in" |
| `sourceControl.appAccess` | query | **unavailable** | App access notice. Fails as "Checking source control app access" |
| `sourceControl.starred` | query | **unavailable** | Star prompt. Fails as "Checking repository stars" |
| `sourceControl.star` | mutation | **unavailable** | Star prompt. Fails as "Starring repositories" |
| `projectClone.start` | mutation | **unavailable** | Clone into a new project. Fails as "Cloning repositories" |
| `projectClone.cancel` | mutation | **unavailable** | Cancel a clone. Fails as "Cancelling a clone" |
| `projectClone.retry` | mutation | **unavailable** | Retry a clone. Fails as "Retrying a clone" |
| `subscribeProjectClones` | stream | **empty** | Clones in progress |

## Pull requests

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `pullRequests.list` | query | **empty** | Pull requests page |
| `pullRequests.listStats` | query | **empty** | Diff sizes in the list |
| `pullRequests.filterOptions` | query | **empty** | List filters and references |
| `pullRequests.summary` | query | **unavailable** | Pull request summary. Fails as "Viewing pull requests" |
| `pullRequests.routing` | query | **unavailable** | Choosing which machine reads a pull request. Fails as "Viewing pull requests" |
| `pullRequests.routingIdentity` | query | **unavailable** | Same, checking the account. Fails as "Viewing pull requests" |
| `pullRequests.stack` | query | **empty** | Stacked pull requests |
| `pullRequests.linkedThreads` | query | **empty** | Threads linked to a pull request |
| `pullRequests.detail` | query | **unavailable** | Pull request panel. Fails as "Viewing pull requests" |
| `pullRequests.preview` | query | **unavailable** | Hover card. Fails as "Viewing pull requests" |
| `pullRequests.checks` | query | **empty** | Checks |
| `pullRequests.activity` | query | **unavailable** | Timeline. Fails as "Viewing pull request activity" |
| `pullRequests.reviewGuide` | query | **unavailable** | Review guide. Fails as "Pull request review guides" |
| `pullRequests.generateReviewGuide` | mutation | **unavailable** | Generate a review guide. Fails as "Pull request review guides" |
| `pullRequests.threadComments` | query | **unavailable** | Review comments. Fails as "Viewing pull request comments" |
| `pullRequests.diffFileContents` | query | **unavailable** | File contents in a diff. Fails as "Viewing pull request diffs" |
| `pullRequests.filesViewed` | query | **unavailable** | Viewed files. Fails as "Tracking viewed pull request files" |
| `pullRequests.changeBreakdown` | query | **unavailable** | Change breakdown. Fails as "Pull request change breakdowns" |
| `pullRequests.setFilesViewed` | mutation | **unavailable** | Mark files viewed. Fails as "Tracking viewed pull request files" |
| `pullRequests.runAction` | mutation | **unavailable** | Merge, close and other actions. Fails as "Pull request actions" |
| `pullRequests.update` | mutation | **unavailable** | Edit title or body. Fails as "Editing pull requests" |
| `pullRequests.comment` | mutation | **unavailable** | Comment. Fails as "Commenting on pull requests" |
| `pullRequests.updateComment` | mutation | **unavailable** | Edit a comment. Fails as "Editing pull request comments" |
| `pullRequests.submitReview` | mutation | **unavailable** | Submit a review. Fails as "Submitting pull request reviews" |
| `pullRequests.replyToThread` | mutation | **unavailable** | Reply to a review thread. Fails as "Replying to pull request comments" |
| `pullRequests.setThreadResolution` | mutation | **unavailable** | Resolve a review thread. Fails as "Resolving pull request comments" |
| `pullRequests.setReaction` | mutation | **unavailable** | React. Fails as "Reacting on pull requests" |
| `pullRequests.invalidate` | mutation | **empty** | Refresh (drops the server's cache) |
| `pullRequests.reportState` | mutation | **unavailable** | Tell the server which state the client saw. Fails as "Syncing pull request state" |
| `pullRequests.subscribeRefreshes` | stream | **stream-idle** | Refresh signals |
| `pullRequests.subscribeLinkedThreadRefreshes` | stream | **stream-idle** | Linked thread refresh signals |
| `pullRequests.reviewerCandidates` | query | **unavailable** | Reviewer picker. Fails as "Listing pull request reviewers" |
| `pullRequests.requestReviewers` | mutation | **unavailable** | Request reviewers. Fails as "Requesting pull request reviewers" |
| `pullRequests.labelCandidates` | query | **unavailable** | Label picker. Fails as "Listing pull request labels" |
| `pullRequests.setLabels` | mutation | **unavailable** | Change labels. Fails as "Editing pull request labels" |

## Issues

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `issues.list` | query | **empty** | Issues page |
| `issues.detail` | query | **unavailable** | Issue panel. Fails as "Viewing issues" |
| `issues.comments` | query | **unavailable** | Issue comments. Fails as "Viewing issue comments" |
| `issues.templates` | query | **unavailable** | New issue templates. Fails as "Loading issue templates" |
| `issues.candidates` | query | **unavailable** | Label and assignee pickers. Fails as "Listing issue labels and assignees" |
| `issues.create` | mutation | **unavailable** | Create an issue. Fails as "Creating issues" |
| `issues.comment` | mutation | **unavailable** | Comment. Fails as "Commenting on issues" |
| `issues.update` | mutation | **unavailable** | Edit an issue. Fails as "Editing issues" |
| `issues.setState` | mutation | **unavailable** | Close or reopen. Fails as "Opening and closing issues" |
| `issues.react` | mutation | **unavailable** | React. Fails as "Reacting on issues" |
| `issues.linkedThreads` | query | **empty** | Threads linked to an issue |
| `issueTrackers.list` | query | **empty** | Issue tracker settings |
| `issueTrackers.connect` | mutation | **unavailable** | Connect a tracker. Fails as "Connecting issue trackers" |
| `issueTrackers.bindProject` | mutation | **unavailable** | Bind a tracker to a project. Fails as "Connecting issue trackers" |

## Terminals

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `terminal.open` | mutation | **unavailable** | Open a terminal. Fails as "The terminal" |
| `terminal.attach` | stream | **unavailable** | Terminal output. Fails as "The terminal" |
| `terminal.observe` | stream | **unavailable** | Read-only terminal output. Fails as "The terminal" |
| `terminal.write` | mutation | **unavailable** | Terminal input. Fails as "The terminal" |
| `terminal.resize` | mutation | **unavailable** | Terminal size. Fails as "The terminal" |
| `terminal.clear` | mutation | **unavailable** | Clear. Fails as "The terminal" |
| `terminal.close` | mutation | **unavailable** | Close. Fails as "The terminal" |
| `subscribeTerminalMetadata` | stream | **empty** | List of running terminals |

## Previews and devices

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `preview.open` | mutation | **unavailable** | Open a browser preview. Fails as "The browser preview" |
| `preview.resize` | mutation | **unavailable** | Resize. Fails as "The browser preview" |
| `preview.adjust` | mutation | **unavailable** | Adjust viewport. Fails as "The browser preview" |
| `preview.close` | mutation | **unavailable** | Close. Fails as "The browser preview" |
| `preview.list` | query | **empty** | A thread's open previews |
| `preview.clearProfile` | mutation | **unavailable** | Clear browser data. Fails as "Clearing preview browser data" |
| `preview.reportProfiles` | mutation | **empty** | Report browser profiles on load |
| `preview.reportStatus` | mutation | **unavailable** | Report preview status. Fails as "The browser preview" |
| `preview.stopLocalServer` | mutation | **unavailable** | Stop a local server. Fails as "Stopping local servers" |
| `subscribePreviewEvents` | stream | **stream-idle** | Preview events |
| `subscribeDiscoveredLocalServers` | stream | **empty** | Detected local servers |
| `device.configure` | mutation | **unavailable** | Device setup. Fails as "Device support" |
| `device.list` | query | **unavailable** | Device panel and settings. Fails as "Device support" |
| `device.testHost` | mutation | **unavailable** | Test a device host. Fails as "Device support" |
| `device.easAccount` | query | **unavailable** | Expo account check. Fails as "Device support" |
| `device.simlockIdentity` | query | **unavailable** | Simlock identity check. Fails as "Device support" |
| `device.open` | mutation | **unavailable** | Open a device. Fails as "Device support" |
| `device.close` | mutation | **unavailable** | Close a device view. Fails as "Device support" |
| `device.shutdown` | mutation | **unavailable** | Shut down a device. Fails as "Device support" |
| `device.detail` | query | **unavailable** | Device detail. Fails as "Device support" |
| `device.action` | mutation | **unavailable** | Device controls. Fails as "Device support" |
| `subscribeDeviceState` | stream | **empty** | Device state |

## Linked environments, remote access and cloud

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `subscribeAuthAccess` | stream | **empty** | Connections settings: pairing links and clients |
| `peerLinks.list` | query | **empty** | Linked environments in settings |
| `peerLinks.names` | query | **empty** | Names of linked environments |
| `peerLinks.link` | mutation | **unavailable** | Link an environment. Fails as "Linking environments" |
| `peerLinks.unlink` | mutation | **unavailable** | Unlink. Fails as "Unlinking environments" |
| `peerLinks.answerRequest` | mutation | **unavailable** | Answer a link request. Fails as "Answering environment link requests" |
| `peerLinks.subscribeThread` | stream | **unavailable** | A linked environment's thread. Fails as "Viewing threads from linked environments" |
| `peerLinks.threadHistoryPage` | query | **unavailable** | Older history of that thread. Fails as "Viewing threads from linked environments" |
| `peerLinks.threadItem` | query | **unavailable** | One entry of that thread. Fails as "Viewing threads from linked environments" |
| `peerLinks.pairClient` | mutation | **unavailable** | Pair with a linked environment. Fails as "Pairing with a linked environment" |
| `peerLinks.pairLink` | mutation | **unavailable** | Pair with a linked environment. Fails as "Pairing with a linked environment" |
| `guestShare.create` | mutation | **unavailable** | Guest share link. Fails as "Guest sharing" |
| `cloud.getRelayClientStatus` | query | **unavailable** | Relay check while linking to the cloud. Fails as "Remote access through the cloud relay" |
| `cloud.installRelayClient` | stream | **unavailable** | Relay install. Fails as "Installing the cloud relay client" |

## Workflows, scheduled tasks and agent requests

| Method | Kind | Status | UI use |
| --- | --- | --- | --- |
| `workflows.subscribe` | stream | **empty** | Workflows page |
| `workflows.counts` | stream | **empty** | Workflow counts |
| `workflows.get` | query | **unavailable** | One workflow run. Fails as "Viewing workflow runs" |
| `workflows.about` | query | **empty** | Runs about a thread or pull request |
| `workflows.answer` | mutation | **unavailable** | Answer a workflow question. Fails as "Answering workflow questions" |
| `workflows.resume` | mutation | **unavailable** | Resume a run. Fails as "Resuming workflows" |
| `workflows.cancel` | mutation | **unavailable** | Cancel a run. Fails as "Cancelling workflows" |
| `workflows.getDefinition` | query | **unavailable** | Workflow editor. Fails as "Viewing workflow definitions" |
| `workflows.saveDefinition` | mutation | **unavailable** | Save a workflow. Fails as "Saving workflows" |
| `workflows.deleteDefinition` | mutation | **unavailable** | Delete a workflow. Fails as "Deleting workflows" |
| `scheduledTasks.subscribe` | stream | **empty** | Scheduled tasks settings and thread automations |
| `scheduledTasks.upsert` | mutation | **unavailable** | Create or edit a task. Fails as "Saving scheduled tasks" |
| `scheduledTasks.setEnabled` | mutation | **unavailable** | Enable or disable. Fails as "Turning scheduled tasks on or off" |
| `scheduledTasks.delete` | mutation | **unavailable** | Delete. Fails as "Deleting scheduled tasks" |
| `scheduledTasks.runNow` | mutation | **unavailable** | Run now. Fails as "Running scheduled tasks" |
| `scheduledTasks.rotateWebhookToken` | mutation | **unavailable** | Rotate a webhook token. Fails as "Scheduled task webhooks" |
| `scheduledTasks.listWebhookDeliveries` | query | **empty** | Webhook delivery list |
| `scheduledTasks.getWebhookDelivery` | query | **unavailable** | One webhook delivery. Fails as "Scheduled task webhooks" |
| `secrets.answerRequest` | mutation | **unavailable** | Answer an agent's secret request. Fails as "Answering secret requests" |
| `agentFeedback.answerRequest` | mutation | **unavailable** | Answer an agent's feedback request. Fails as "Answering agent feedback requests" |
