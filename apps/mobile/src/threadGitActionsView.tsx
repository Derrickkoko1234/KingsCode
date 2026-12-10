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
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Alert, StyleSheet, Text, TextInput, View } from "react-native";

import { useBrowserColors } from "./browserRows.tsx";
import { ThreadActionButton } from "./threadActionButton.tsx";
import { ThreadBranchSheet } from "./threadBranchSheet.tsx";
import { ThreadPullRequestCard, type ThreadPullRequestMetadata } from "./threadPullRequestCard.tsx";
import {
  actionIncludesCommit,
  availableGitActions,
  branchSwitchTarget,
  gitActionProgressLabel,
} from "./threadGitActions.ts";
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
  const [commitMessage, setCommitMessage] = useState("");
  const [sheet, setSheet] = useState<Pick<Checkout, "session" | "cwd">>();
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

  function runAction(
    initial: Checkout,
    label: string,
    execute: (current: () => Checkout) => Promise<string | undefined>,
    confirmation?: Confirmation,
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
        if (started) setStatusRevision((revision) => revision + 1);
      }
    })();
  }

  function runStacked(action: GitStackedAction) {
    if (!checkout) return;
    const label = ACTION_LABELS[action];
    const refName = checkout.status.refName;
    const confirmation =
      refName && requiresDefaultBranchConfirmation(action, checkout.status.isDefaultRef)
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
        const { session, cwd, projection, status } = current();
        if (
          !availableGitActions(status).stacked.includes(action) ||
          (requiresDefaultBranchConfirmation(action, status.isDefaultRef) && !confirmation)
        ) {
          throw new Error("This Git action is no longer available.");
        }
        const message = actionIncludesCommit(action) ? commitMessage.trim() : "";
        const outcome = await session.runGitAction(
          {
            actionId: randomUUID(),
            cwd,
            action,
            threadId: projection.thread.id,
            projectId: projection.thread.projectId,
            ...(message && { commitMessage: message }),
          },
          (event) => setProgress(gitActionProgressLabel(event)),
        );
        if (outcome.commit.status === "created") setCommitMessage("");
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

  return (
    <>
      <Text style={{ color: colors.muted }}>
        {status?.isRepo === false
          ? "No Git repository"
          : status
            ? (status.refName ?? "Detached HEAD")
            : (branch ?? "Branch unavailable")}
      </Text>
      {pullRequestMetadata && (
        <ThreadPullRequestCard
          environmentId={environmentId}
          thread={pullRequestMetadata}
          status={status ?? null}
          session={session}
          busy={busy}
        />
      )}
      {status?.isRepo && (
        <>
          <Text style={{ color: colors.muted }}>
            {status.hasUpstream
              ? `${status.aheadCount} ahead · ${status.behindCount} behind`
              : "No upstream branch"}
          </Text>
          <Text style={{ color: colors.muted }}>
            Working tree · {status.workingTree.files.length} changed · +
            {status.workingTree.insertions} −{status.workingTree.deletions}
          </Text>
          {stacked.some(actionIncludesCommit) && (
            <TextInput
              accessibilityLabel="Commit message, optional"
              editable={!disabled}
              maxLength={10_000}
              multiline
              onChangeText={setCommitMessage}
              placeholder="Commit message (leave blank to auto-generate)"
              placeholderTextColor={colors.muted}
              style={[styles.input, { color: colors.text, borderColor: colors.line }]}
              value={commitMessage}
            />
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
              onPress={() => {
                if (checkout && !running.current)
                  setSheet({ session: checkout.session, cwd: checkout.cwd });
              }}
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
      {checkout && sheet?.session === checkout.session && sheet.cwd === checkout.cwd && (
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
    </>
  );
}

const styles = StyleSheet.create({
  actions: { flexDirection: "row", flexWrap: "wrap", alignItems: "center", gap: 8 },
  input: { minHeight: 52, borderWidth: 1, borderRadius: 8, padding: 10, textAlignVertical: "top" },
});
