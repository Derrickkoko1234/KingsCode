import { BottomSheetFlatList } from "@gorhom/bottom-sheet";
import {
  deriveThreadStructureRuntime,
  threadRuntimeHasInterruptibleRun,
} from "@t3tools/client-runtime/state/thread-execution";
import { resolveMergeBackTargetThreadId } from "@t3tools/client-runtime/state/thread-relationships";
import { resolveLatestMergeBackRun } from "@t3tools/client-runtime/state/thread-workflows";
import { requiresDefaultBranchConfirmation } from "@t3tools/client-runtime/state/vcs";
import {
  CommandId,
  type GitStackedAction,
  type OrchestrationV2ThreadProjection,
  type ThreadId,
  type VcsRef,
  type VcsStatusResult,
} from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { SymbolView } from "expo-symbols";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Alert, StyleSheet, Text, TextInput, View } from "react-native";

import { AppBottomSheet } from "./AppBottomSheet.tsx";
import { spacing, useBrowserColors } from "./browserRows.tsx";
import { readStageableHunks, type GitHunk } from "./gitHunks.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import { DiffCounts } from "./threadChangesView.tsx";
import { ThreadBranchSheet } from "./threadBranchSheet.tsx";
import { ThreadPullRequestCard, type ThreadPullRequestMetadata } from "./threadPullRequestCard.tsx";
import {
  actionIncludesCommit,
  availableGitActions,
  branchSwitchTarget,
  commitFilePathsError,
  deselectAfterStagingHunk,
  gitActionProgressLabel,
} from "./threadGitActions.ts";
import { ThreadGitHunks } from "./threadGitActionsHunks.tsx";
import type { ThreadSession } from "./watchThread.ts";

const ACTION_LABELS: Record<GitStackedAction, string> = {
  commit: "Commit",
  commit_push: "Commit & push",
  commit_push_pr: "Commit, push & create PR",
  push: "Push",
  create_pr: "Create PR",
};

const WORKTREE_CHANGE_BLOCKED = "Stop the current turn to switch worktrees.";

type Confirmation = { readonly title: string; readonly message: string; readonly label: string };

function confirmAction({ title, message, label }: Confirmation) {
  return new Promise<boolean>((resolve) => {
    Alert.alert(title, message, [
      { text: "Cancel", style: "cancel", onPress: () => resolve(false) },
      { text: label, style: "destructive", onPress: () => resolve(true) },
    ]);
  });
}

interface Checkout {
  readonly session: ThreadSession;
  readonly cwd: string;
  readonly projectCwd: string;
  readonly projection: OrchestrationV2ThreadProjection;
  readonly status: VcsStatusResult;
  readonly worktreePath: string | null;
  readonly isWorktreeChangeBlocked: boolean;
}

function switchTarget(checkout: Checkout, ref: VcsRef) {
  return branchSwitchTarget(
    ref,
    checkout.projectCwd,
    checkout.worktreePath,
    checkout.worktreePath === null ? checkout.status.workingTree.rootPath : undefined,
  );
}

async function updateThreadCheckout(
  checkout: Checkout,
  branch: string | null,
  worktreePath: string | null,
) {
  const { session, projection } = checkout;
  try {
    await session.dispatch({
      type: "thread.metadata.update",
      commandId: CommandId.make(randomUUID()),
      threadId: projection.thread.id,
      branch,
      worktreePath,
    });
  } catch (error) {
    throw new Error(
      `Could not update the thread’s checkout. ${error instanceof Error ? error.message : ""}`.trim(),
    );
  }
}

/** Shows live checkout status and runs Git actions through the thread's connected machine. */
export function ThreadGitActions({
  environmentId,
  cwd,
  projectCwd,
  session,
  projection,
  branch,
  pullRequestMetadata,
  resolveThreadTitle,
  onOpenThread,
}: {
  readonly environmentId: string;
  readonly cwd: string | undefined;
  readonly projectCwd: string | undefined;
  readonly session: ThreadSession | undefined;
  readonly projection: OrchestrationV2ThreadProjection | undefined;
  readonly branch: string | null | undefined;
  readonly pullRequestMetadata: ThreadPullRequestMetadata | undefined;
  readonly resolveThreadTitle: (id: ThreadId) => string | undefined;
  readonly onOpenThread: (id: ThreadId) => void;
}) {
  const colors = useBrowserColors();
  const [statusRevision, setStatusRevision] = useState(0);
  const [snapshot, setSnapshot] = useState<{
    readonly session: ThreadSession;
    readonly cwd: string;
    readonly revision: number;
    readonly status: VcsStatusResult | null;
  }>();
  const [selection, setSelection] = useState<{
    cwd: string;
    branch: string | null;
    paths: Set<string>;
  }>();
  // Hunks staged from this screen, by file. The diff against HEAD can't show what is staged.
  const [stagedHunks, setStagedHunks] = useState<{
    cwd: string;
    branch: string | null;
    hunks: ReadonlyMap<string, ReadonlySet<string>>;
  }>();
  const [hunkPath, setHunkPath] = useState<string>();
  const [commitMessage, setCommitMessage] = useState("");
  const [commitOnNewBranch, setCommitOnNewBranch] = useState(false);
  const [sheet, setSheet] = useState<
    Pick<Checkout, "session" | "cwd"> & { kind: "files" | "branches" }
  >();
  const [progress, setProgress] = useState<string>();
  const [result, setResult] = useState<{ readonly message: string; readonly failed: boolean }>();
  const running = useRef(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!session || !cwd) return;
    return session.subscribeGitStatus(
      cwd,
      (status) => setSnapshot({ session, cwd, revision: statusRevision, status }),
      () => setSnapshot({ session, cwd, revision: statusRevision, status: null }),
    );
  }, [session, cwd, statusRevision]);

  const status =
    snapshot?.session === session && snapshot?.cwd === cwd && snapshot?.revision === statusRevision
      ? snapshot.status
      : undefined;
  const selected =
    selection && selection.cwd === cwd && selection.branch === status?.refName
      ? selection.paths
      : undefined;
  // Keep stale selections intact so commitFilePathsError can reject them before the request.
  const selectedPaths = selected ? [...selected] : undefined;
  const hunksStagedHere =
    stagedHunks && stagedHunks.cwd === cwd && stagedHunks.branch === status?.refName
      ? stagedHunks.hunks
      : undefined;
  const runtime = projection ? deriveThreadStructureRuntime(projection) : null;
  const checkout: Checkout | null =
    session && cwd && projectCwd && projection && status?.isRepo
      ? {
          session,
          cwd,
          projectCwd,
          projection,
          status,
          worktreePath: projection.thread.worktreePath,
          isWorktreeChangeBlocked:
            runtime?.status === "running" ||
            runtime?.status === "waiting" ||
            threadRuntimeHasInterruptibleRun(runtime),
        }
      : null;
  const latest = useRef<Checkout | null>(null);
  useLayoutEffect(() => {
    latest.current = checkout;
    return () => {
      latest.current = null;
    };
  }, [checkout]);

  const { stacked, canPull } = availableGitActions(status);
  const mergeTarget = projection?.thread.worktreePath
    ? resolveMergeBackTargetThreadId(projection)
    : null;
  const mergeRun = mergeTarget && projection ? resolveLatestMergeBackRun(projection) : null;
  const disabled = busy || checkout === null;

  const currentSheet =
    checkout && sheet?.session === checkout.session && sheet.cwd === checkout.cwd
      ? sheet.kind
      : undefined;

  function openSheet(kind: "files" | "branches") {
    if (checkout && !running.current)
      setSheet({ kind, session: checkout.session, cwd: checkout.cwd });
  }

  function runAction(
    initial: Checkout,
    label: string,
    execute: (current: () => Checkout) => Promise<string | undefined>,
    confirmation?: Confirmation,
    // The daemon pushes status after staging. Resubscribing would close the file picker.
    shouldResubscribeStatus = true,
  ) {
    if (running.current || !latest.current) return;
    running.current = true;
    setBusy(true);
    setResult(undefined);
    // A confirmation can outlive a disconnect or checkout change. Recheck before the RPC.
    const current = () => {
      const value = latest.current;
      if (
        !value ||
        value.session !== initial.session ||
        value.cwd !== initial.cwd ||
        value.worktreePath !== initial.worktreePath ||
        value.status.refName !== initial.status.refName ||
        value.status.hasWorkingTreeChanges !== initial.status.hasWorkingTreeChanges
      ) {
        throw new Error("The checkout changed or went offline. Review Git status and try again.");
      }
      return value;
    };
    void (async () => {
      let started = false;
      try {
        if (confirmation && !(await confirmAction(confirmation))) return;
        current();
        started = true;
        setProgress(label);
        const message = await execute(current);
        if (message === undefined) started = false;
        else setResult({ message, failed: false });
      } catch (error) {
        setResult({
          message: error instanceof Error ? error.message : `${label} failed.`,
          failed: true,
        });
        setSheet(undefined);
      } finally {
        running.current = false;
        setBusy(false);
        setProgress(undefined);
        // A stacked action can fail after committing or pushing. Read the stream again either way.
        if (started && shouldResubscribeStatus) setStatusRevision((revision) => revision + 1);
      }
    })();
  }

  function runStacked(action: GitStackedAction) {
    if (!checkout) return;
    const label = ACTION_LABELS[action];
    const refName = checkout.status.refName;
    // The daemon only creates the branch when the action commits, as web requires.
    const featureBranch = commitOnNewBranch && actionIncludesCommit(action);
    const confirmation =
      refName &&
      !featureBranch &&
      requiresDefaultBranchConfirmation(action, checkout.status.isDefaultRef)
        ? {
            title: `${label} on the default branch?`,
            message: `This will ${label.toLowerCase()} on “${refName}”.`,
            label,
          }
        : undefined;
    runAction(
      checkout,
      label,
      async (current) => {
        const active = current();
        const { session, cwd, projection, status } = active;
        if (
          !availableGitActions(status).stacked.includes(action) ||
          (!featureBranch &&
            requiresDefaultBranchConfirmation(action, status.isDefaultRef) &&
            !confirmation)
        ) {
          throw new Error("This Git action is no longer available.");
        }
        const message = actionIncludesCommit(action) ? commitMessage.trim() : "";
        const stagedOnly = actionIncludesCommit(action) && selected?.size === 0;
        const filePaths = actionIncludesCommit(action) && !stagedOnly ? selectedPaths : undefined;
        const filePathsError =
          filePaths && commitFilePathsError(filePaths, status.workingTree.files);
        if (filePathsError) throw new Error(filePathsError);
        const outcome = await session.runGitAction(
          {
            actionId: randomUUID(),
            cwd,
            action,
            threadId: projection.thread.id,
            projectId: projection.thread.projectId,
            ...(message && { commitMessage: message }),
            ...(featureBranch && { featureBranch }),
            ...(stagedOnly && { stagedOnly }),
            ...(filePaths && { filePaths }),
          },
          (event) => setProgress(gitActionProgressLabel(event)),
        );
        if (outcome.commit.status === "created") {
          setCommitMessage("");
          setSelection(undefined);
          setStagedHunks(undefined);
          setCommitOnNewBranch(false);
        }
        // Follow the new branch as web does. The checkout itself has already switched.
        if (outcome.branch.status === "created" && outcome.branch.name) {
          await updateThreadCheckout(active, outcome.branch.name, active.worktreePath);
        }
        return [
          outcome.toast.title,
          outcome.toast.description ?? outcome.commit.subject,
          outcome.pr.url,
        ]
          .filter(Boolean)
          .join("\n");
      },
      confirmation,
    );
  }

  function stageHunk(path: string, hunk: GitHunk) {
    if (!checkout) return;
    runAction(
      checkout,
      "Staging hunk…",
      async (current) => {
        const { session, cwd, status } = current();
        if (!status.workingTree.files.some((file) => file.path === path)) {
          throw new Error("This file no longer has changes. Review Git status and try again.");
        }
        // Read the diff again so a hunk edited on the computer is never staged from a stale view.
        const latestHunks = readStageableHunks(
          (await session.readWorkingTreeFileDiff(cwd, path)).sources,
          path,
        );
        const latestHunk =
          "hunks" in latestHunks
            ? latestHunks.hunks.find((item) => item.text === hunk.text)
            : undefined;
        if (!latestHunk) {
          throw new Error("This hunk changed on your computer. Review it again before staging.");
        }
        const { refName } = current().status;
        // `git apply --cached` only adds to the index, so earlier staged changes stay staged.
        await session.stageGitHunk({ cwd, patch: latestHunk.patch });
        setStagedHunks((previous) => {
          const hunks = new Map<string, ReadonlySet<string>>(
            previous?.cwd === cwd && previous.branch === refName ? previous.hunks : undefined,
          );
          hunks.set(path, new Set(hunks.get(path)).add(hunk.text));
          return { cwd, branch: refName, hunks };
        });
        setSelection((previous) => ({
          cwd,
          branch: refName,
          paths: deselectAfterStagingHunk(
            previous?.cwd === cwd && previous.branch === refName ? previous.paths : undefined,
            status.workingTree.files,
            path,
          ),
        }));
        return `Staged a hunk of ${path}. The file is deselected so the commit keeps only its staged hunks.`;
      },
      undefined,
      false,
    );
  }

  function switchBranch(ref: VcsRef) {
    if (!checkout || (!ref.isRemote && checkout.status.refName === ref.name)) return;
    runAction(checkout, "Switching branches…", async (current) => {
      const { session } = current();
      // A listed worktree may have switched branches since the daemon built the result.
      const confirmed = ref.worktreePath
        ? await session
            .listRefs({ cwd: ref.worktreePath, query: ref.name, refKind: "local", limit: 1 })
            .then(
              (result) =>
                result.refs.some(
                  (item) => !item.isRemote && item.current && item.name === ref.name,
                ),
              () => false,
            )
        : false;
      const active = current();
      const selected = switchTarget(active, confirmed ? ref : { ...ref, worktreePath: null });
      const moves = selected.worktreePath !== active.worktreePath;
      if (moves && active.isWorktreeChangeBlocked) throw new Error(WORKTREE_CHANGE_BLOCKED);
      if (moves || active.status.hasWorkingTreeChanges) {
        const proceed = await confirmAction({
          title: moves
            ? "Switch the thread’s checkout?"
            : "Switch branches with uncommitted changes?",
          message: moves
            ? `This will move the thread to the checkout for “${ref.name}”. Local changes stay in their worktree. Git will stop if checking out the branch would overwrite any changes.`
            : `Git will try to carry your uncommitted changes to “${ref.name}”. It will stop if the switch would overwrite them.`,
          label: "Switch",
        });
        if (!proceed) return;
      }
      setSheet(undefined);
      const beforeSwitch = current();
      if (moves && beforeSwitch.isWorktreeChangeBlocked) throw new Error(WORKTREE_CHANGE_BLOCKED);
      const branch =
        confirmed && moves
          ? ref.name
          : (await session.switchRef({ cwd: selected.cwd, refName: ref.name })).refName;
      if (moves) {
        const latestCheckout = current();
        if (latestCheckout.isWorktreeChangeBlocked) throw new Error(WORKTREE_CHANGE_BLOCKED);
        const providerSession = latestCheckout.projection.providerSessions.findLast(
          (item) => item.status !== "stopped" && item.status !== "error",
        );
        if (providerSession) {
          await session.dispatch({
            type: "provider-session.detach",
            commandId: CommandId.make(randomUUID()),
            threadId: active.projection.thread.id,
            providerSessionId: providerSession.id,
            reason: "client-requested",
          });
        }
      }
      await updateThreadCheckout(active, branch, selected.worktreePath);
      return branch === null
        ? `Checked out ${ref.name} with detached HEAD.`
        : `Switched to ${branch}.`;
    });
  }

  function createBranch(refName: string) {
    if (!checkout) return;
    runAction(
      checkout,
      "Creating branch…",
      async (current) => {
        setSheet(undefined);
        const active = current();
        const created = await active.session.createRef({
          cwd: active.cwd,
          refName,
          switchRef: true,
        });
        await updateThreadCheckout(active, created.refName, active.worktreePath);
        return `Created and switched to ${created.refName}.`;
      },
      checkout.status.hasWorkingTreeChanges
        ? {
            title: "Create a branch with uncommitted changes?",
            message: `This will create “${refName}” from the current checkout and carry your uncommitted changes onto it.`,
            label: "Create and switch",
          }
        : undefined,
    );
  }

  function mergeBack() {
    if (!checkout || !mergeTarget || !mergeRun) return;
    const targetTitle = resolveThreadTitle(mergeTarget);
    runAction(
      checkout,
      "Merging conversation back…",
      async (current) => {
        const { session, projection } = current();
        const run = resolveLatestMergeBackRun(projection);
        if (resolveMergeBackTargetThreadId(projection) !== mergeTarget || run?.id !== mergeRun.id) {
          throw new Error("The fork has changed. Review the conversation and try again.");
        }
        await session.dispatch({
          type: "thread.merge_back",
          commandId: CommandId.make(randomUUID()),
          createdBy: "user",
          creationSource: "mobile",
          sourceThreadId: projection.thread.id,
          targetThreadId: mergeTarget,
          sourcePoint: { type: "run", runId: run.id },
        });
        onOpenThread(mergeTarget);
        return "Sent to the source conversation.";
      },
      {
        title: "Merge back to the source conversation?",
        message: `This will send the conversation since the fork was created to ${targetTitle ? `“${targetTitle}”` : "its source thread"} as a message for its agent.`,
        label: "Merge back",
      },
    );
  }

  // Shown in the panel and in the file picker, which covers the panel while hunks are staged.
  const feedback = (
    <>
      {progress && (
        <Text accessibilityLiveRegion="polite" style={{ color: colors.muted }}>
          {progress}
        </Text>
      )}
      {result && (
        <Text
          accessibilityRole={result.failed ? "alert" : undefined}
          accessibilityLiveRegion="polite"
          selectable
          style={{ color: result.failed ? colors.action : colors.online }}
        >
          {result.message}
        </Text>
      )}
    </>
  );

  return (
    <View style={[styles.panel, { backgroundColor: colors.card }]}>
      <View style={styles.branch}>
        <SymbolView
          name={{ ios: "arrow.triangle.branch", android: "fork_right" }}
          tintColor={colors.accent}
          size={24}
        />
        <View style={styles.branchInfo}>
          <Text style={[styles.branchName, { color: colors.text }]}>
            {status?.isRepo === false
              ? "No Git repository"
              : status
                ? (status.refName ?? "Detached HEAD")
                : (branch ?? "Branch unavailable")}
          </Text>
          {status?.isRepo && (
            <Text style={{ color: colors.muted }}>
              {status.hasUpstream
                ? `${status.aheadCount} ahead · ${status.behindCount} behind`
                : "No upstream branch"}
            </Text>
          )}
        </View>
      </View>
      {status?.isRepo && (
        <>
          <View style={styles.actions}>
            <Text style={{ color: colors.text }}>
              Working tree · {status.workingTree.files.length} changed
            </Text>
            <DiffCounts
              additions={status.workingTree.insertions}
              deletions={status.workingTree.deletions}
            />
          </View>
          {stacked.some(actionIncludesCommit) && status.workingTree.files.length > 0 && (
            <ThreadActionButton
              label={
                selectedPaths?.length === 0
                  ? "Commit staged changes only"
                  : selectedPaths
                    ? `Stage ${selectedPaths.length} of ${status.workingTree.files.length} files`
                    : "Stage all files"
              }
              detail="Choose files to stage when committing, or stage single hunks now. Already staged changes are included."
              disabled={disabled}
              onPress={() => openSheet("files")}
            />
          )}
          {checkout && currentSheet === "files" && (
            <AppBottomSheet size="expandable" onClose={() => setSheet(undefined)}>
              <View style={styles.picker}>
                <View style={styles.actions}>
                  <Text
                    accessibilityRole="header"
                    style={[styles.branchName, styles.grow, { color: colors.text }]}
                  >
                    Stage on commit
                  </Text>
                  <ThreadActionButton label="Done" onPress={() => setSheet(undefined)} />
                </View>
                <View style={styles.actions}>
                  <ThreadActionButton label="Select all" onPress={() => setSelection(undefined)} />
                  <ThreadActionButton
                    label="Staged only"
                    onPress={() =>
                      setSelection({ cwd: checkout.cwd, branch: status.refName, paths: new Set() })
                    }
                  />
                </View>
                <Text style={{ color: colors.muted }}>
                  Changes already staged on your computer will also be committed. Staging a hunk
                  deselects its file so the rest of the file stays out of the commit.
                </Text>
                {feedback}
                <BottomSheetFlatList
                  contentContainerStyle={styles.choices}
                  data={status.workingTree.files}
                  keyExtractor={(file) => file.path}
                  renderItem={({ item }) => {
                    const stagedTexts = hunksStagedHere?.get(item.path);
                    const showsHunks = hunkPath === item.path;
                    return (
                      <View style={styles.choice}>
                        <ThreadActionButton
                          role="checkbox"
                          label={stagedTexts ? `${item.path} · hunks staged` : item.path}
                          detail={
                            stagedTexts
                              ? "Selecting it also stages the rest of the file."
                              : undefined
                          }
                          checked={selected?.has(item.path) ?? true}
                          onPress={() => {
                            const paths = new Set(
                              selected ?? status.workingTree.files.map((file) => file.path),
                            );
                            if (paths.has(item.path)) paths.delete(item.path);
                            else paths.add(item.path);
                            setSelection({ cwd: checkout.cwd, branch: status.refName, paths });
                          }}
                        />
                        <ThreadActionButton
                          label={showsHunks ? "Hide hunks" : "Stage hunks…"}
                          accessibilityLabel={`${showsHunks ? "Hide" : "Show"} hunks of ${item.path}`}
                          onPress={() => setHunkPath(showsHunks ? undefined : item.path)}
                        />
                        {showsHunks && (
                          <ThreadGitHunks
                            session={checkout.session}
                            cwd={checkout.cwd}
                            path={item.path}
                            disabled={disabled}
                            isStaged={(hunk) => stagedTexts?.has(hunk.text) ?? false}
                            onStage={(hunk) => stageHunk(item.path, hunk)}
                          />
                        )}
                      </View>
                    );
                  }}
                />
              </View>
            </AppBottomSheet>
          )}
          {stacked.some(actionIncludesCommit) && (
            <TextInput
              accessibilityLabel="Commit message, optional"
              editable={!disabled}
              maxLength={10_000}
              multiline
              onChangeText={setCommitMessage}
              placeholder="Commit message (leave blank to auto-generate)"
              placeholderTextColor={colors.muted}
              style={[styles.input, { color: colors.text, backgroundColor: colors.background }]}
              value={commitMessage}
            />
          )}
          {stacked.some(actionIncludesCommit) && (
            <ThreadActionButton
              role="checkbox"
              label="Commit on a new branch"
              detail="Creates and switches to a new feature branch before committing, so nothing lands on the current branch."
              checked={commitOnNewBranch}
              disabled={disabled}
              onPress={() => setCommitOnNewBranch((value) => !value)}
            />
          )}
          {selected?.size === 0 && (
            <Text style={{ color: colors.muted }}>
              Only changes already staged on your computer will be committed, including hunks staged
              here.
            </Text>
          )}
          <View style={styles.actions}>
            {stacked.map((action) => (
              <ThreadActionButton
                key={action}
                label={ACTION_LABELS[action]}
                disabled={disabled}
                onPress={() => runStacked(action)}
              />
            ))}
            {canPull && (
              <ThreadActionButton
                label="Pull"
                disabled={disabled}
                onPress={() => {
                  if (!checkout) return;
                  runAction(checkout, "Pulling latest changes…", async (current) => {
                    const { session, cwd, status } = current();
                    if (!availableGitActions(status).canPull)
                      throw new Error("Pull is no longer available.");
                    const pulled = await session.pull(cwd);
                    return pulled.status === "pulled"
                      ? `Updated ${pulled.refName} from ${pulled.upstreamRef ?? "upstream"}.`
                      : `${pulled.refName} is already up to date.`;
                  });
                }}
              />
            )}
            <ThreadActionButton
              label="Branches"
              disabled={disabled}
              onPress={() => openSheet("branches")}
            />
            {mergeTarget && (
              <ThreadActionButton
                label="Merge back"
                detail={
                  mergeRun ? undefined : "Complete a run in this fork before merging it back."
                }
                disabled={disabled || !mergeRun}
                onPress={mergeBack}
              />
            )}
          </View>
        </>
      )}
      {session && cwd && status === undefined && (
        <Text style={{ color: colors.muted }}>Loading Git status…</Text>
      )}
      {status === null && (
        <View style={styles.actions}>
          <Text accessibilityRole="alert" style={{ color: colors.text }}>
            Git status unavailable.
          </Text>
          <ThreadActionButton
            label="Retry Git status"
            disabled={busy}
            onPress={() => setStatusRevision((revision) => revision + 1)}
          />
        </View>
      )}
      {feedback}
      {pullRequestMetadata && (
        <ThreadPullRequestCard
          environmentId={environmentId}
          thread={pullRequestMetadata}
          status={status ?? null}
          session={session}
          busy={busy}
        />
      )}
      {checkout && currentSheet === "branches" && (
        <ThreadBranchSheet
          session={checkout.session}
          cwd={checkout.cwd}
          branch={checkout.status.refName}
          disabled={disabled}
          onClose={() => setSheet(undefined)}
          onSwitch={switchBranch}
          onCreate={createBranch}
          switchBlockedReason={(ref) =>
            checkout.isWorktreeChangeBlocked &&
            switchTarget(checkout, ref).worktreePath !== checkout.worktreePath
              ? WORKTREE_CHANGE_BLOCKED
              : undefined
          }
        />
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  picker: { flex: 1, padding: spacing.lg, gap: spacing.md },
  grow: { flex: 1 },
  choices: { gap: spacing.sm, paddingBottom: spacing.xxl },
  choice: { gap: spacing.xs },
  panel: { padding: spacing.lg, gap: spacing.md, borderRadius: 18, borderCurve: "continuous" },
  branch: { flexDirection: "row", gap: spacing.md, alignItems: "center" },
  branchInfo: { flex: 1, gap: 2 },
  branchName: { fontSize: 17, fontWeight: "600" },
  actions: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
  input: {
    minHeight: 74,
    fontSize: 16,
    borderRadius: 12,
    padding: spacing.md,
    textAlignVertical: "top",
  },
});
