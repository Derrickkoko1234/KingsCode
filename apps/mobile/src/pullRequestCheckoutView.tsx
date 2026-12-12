// Resolves a PR before checkout and opens a real thread on its prepared branch or worktree.
import {
  CommandId,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  ThreadId,
  type GitPreparePullRequestThreadResult,
  type OrchestrationProjectShell,
  type PullRequestDetail,
  type PullRequestRef,
} from "@t3tools/contracts";
import { randomUUID } from "expo-crypto";
import { useCallback, useLayoutEffect, useRef, useState } from "react";
import { ActivityIndicator, Alert, StyleSheet, Text, View } from "react-native";

import { CapsuleButton, spacing, useBrowserColors } from "./browserRows.tsx";
import { resolveThreadDefaults } from "./newThread.ts";
import { usePullRequestRead } from "./pullRequestReads.ts";
import {
  matchesPullRequest,
  pullRequestCheckoutInput,
  pullRequestMatchesCheckoutRepository,
  type PullRequestCheckoutMode,
} from "./pullRequests.ts";
import { ThreadActionButton } from "./threadActionButton.tsx";
import type { ThreadSession } from "./watchThread.ts";

interface CheckoutAttempt {
  readonly threadId: ThreadId;
  readonly prepared: GitPreparePullRequestThreadResult;
  readonly created: boolean;
}

function confirmLocalCheckout(number: number) {
  return new Promise<boolean>((resolve) => {
    Alert.alert(
      `Check out pull request #${number} locally?`,
      "This switches the branch in the project's main working tree on the paired machine.",
      [
        { text: "Cancel", style: "cancel", onPress: () => resolve(false) },
        { text: "Check out locally", style: "destructive", onPress: () => resolve(true) },
      ],
    );
  });
}

async function threadDefaults(session: ThreadSession, project: OrchestrationProjectShell) {
  return resolveThreadDefaults(await session.pullRequests.getServerConfig(), project, Date.now());
}

/** Offers the Local and Worktree options from web's PullRequestThreadDialog.tsx. */
export function PullRequestCheckout({
  detail,
  reference,
  project,
  session,
  disabled,
  threadExists,
  onOpenThread,
}: {
  readonly detail: PullRequestDetail;
  readonly reference: PullRequestRef;
  readonly project: OrchestrationProjectShell | undefined;
  readonly session: ThreadSession | undefined;
  readonly disabled: boolean;
  readonly threadExists: (threadId: ThreadId) => boolean;
  readonly onOpenThread: (threadId: ThreadId, isOnPullRequestHead: boolean) => void;
}) {
  const colors = useBrowserColors();
  const [open, setOpen] = useState(false);
  const [retry, setRetry] = useState(0);
  const [busy, setBusy] = useState<PullRequestCheckoutMode | null>(null);
  const [failure, setFailure] = useState<string>();
  const [attempt, setAttempt] = useState<CheckoutAttempt>();
  const running = useRef(false);
  const checkoutThreadId = useRef<ThreadId>(undefined);
  const current = useRef<{
    session: ThreadSession;
    cwd: string;
    url: string;
    threadExists: typeof threadExists;
  } | null>(null);
  const repoMatches = pullRequestMatchesCheckoutRepository(reference, project?.repositoryIdentity);
  const cwd =
    repoMatches && detail.workspaceRoot === project?.workspaceRoot
      ? detail.workspaceRoot
      : undefined;
  const url = matchesPullRequest(reference, detail.url) ? detail.url : undefined;
  useLayoutEffect(() => {
    current.current =
      session && cwd && url && !disabled ? { session, cwd, url, threadExists } : null;
    return () => {
      current.current = null;
    };
  }, [session, cwd, url, disabled, threadExists]);

  const resolve = useCallback(
    async (signal: AbortSignal) => {
      if (!session || !cwd || !url) throw new Error("Pull request is unavailable.");
      const result = await session.pullRequests.resolve({ cwd, reference: url }, signal);
      if (
        result.pullRequest.number !== reference.number ||
        !matchesPullRequest(reference, result.pullRequest.url)
      ) {
        throw new Error("Pull request identity changed.");
      }
      return result.pullRequest;
    },
    [session, cwd, url, reference],
  );
  const resolution = usePullRequestRead(
    open && !attempt && session && cwd && url ? resolve : undefined,
    retry,
    "Could not resolve this pull request on the machine.",
  );
  const available = !!session && !!cwd && !!url && !disabled;

  async function openThread(mode: PullRequestCheckoutMode) {
    if (!session || !project || !available || running.current) return;
    const startingTarget = current.current;
    if (!startingTarget) return;
    running.current = true;
    setBusy(mode);
    setFailure(undefined);
    let message = "Could not prepare the pull request checkout.";
    let completedAttempt = attempt;
    const isCurrent = () => {
      const target = current.current;
      return (
        target?.session === startingTarget.session &&
        target.cwd === startingTarget.cwd &&
        target.url === startingTarget.url
      );
    };
    try {
      const confirmed =
        completedAttempt !== undefined ||
        mode === "worktree" ||
        (await confirmLocalCheckout(reference.number));
      if (!confirmed) return;
      message =
        "The checkout went offline or changed. Try again when the pull request is available.";
      if (!isCurrent()) throw new Error();

      // Reuse the worktree destination if the connection drops before prepare replies.
      const threadId =
        completedAttempt?.threadId ?? (checkoutThreadId.current ??= ThreadId.make(randomUUID()));
      const checkout = completedAttempt
        ? null
        : pullRequestCheckoutInput({
            cwd,
            reference,
            resolved: !resolution.loading && !resolution.error ? resolution.value : undefined,
            mode,
            threadId,
            online: isCurrent(),
            busy: false,
            confirmed,
          });
      if (!completedAttempt && !checkout) throw new Error();

      message = "Could not read this project's thread defaults.";
      const needsThread = !completedAttempt?.created && !current.current?.threadExists(threadId);
      const defaults = needsThread ? await threadDefaults(session, project) : undefined;
      if (needsThread && !defaults?.selection) {
        message = "Enable a model provider on this machine before opening a thread.";
        throw new Error();
      }

      if (checkout) {
        message =
          "The checkout went offline or changed. Try again when the pull request is available.";
        if (!isCurrent()) throw new Error();
        message =
          mode === "local"
            ? "Could not check out the pull request locally. Check the working tree and try again."
            : "Could not prepare the pull request worktree.";
        const prepared = await session.pullRequests.prepare(checkout);
        completedAttempt = { threadId, prepared, created: false };
        setAttempt(completedAttempt);
      }
      if (!completedAttempt) return;
      const { prepared } = completedAttempt;
      message = "The prepared checkout could not be matched to this pull request.";
      if (
        prepared.pullRequest.number !== reference.number ||
        !matchesPullRequest(reference, prepared.pullRequest.url)
      ) {
        throw new Error();
      }

      if (!completedAttempt.created && !current.current?.threadExists(threadId)) {
        message = "Checkout prepared. Could not create its thread. Retry to use the same checkout.";
        if (!defaults?.selection) throw new Error();
        await session.dispatch({
          type: "thread.create",
          commandId: CommandId.make(randomUUID()),
          threadId,
          createdBy: "user",
          creationSource: "mobile",
          projectId: project.id,
          title: `#${reference.number} ${prepared.pullRequest.title}`,
          modelSelection: defaults.selection,
          runtimeMode: defaults.runtimeMode,
          interactionMode: DEFAULT_PROVIDER_INTERACTION_MODE,
          branch: prepared.branch,
          worktreePath: prepared.worktreePath,
        });
        setAttempt({ ...completedAttempt, created: true });
      }

      message = "Thread created. Could not link its pull request. Retry to finish opening it.";
      await session.dispatch({
        type: "thread.pull-request.link",
        commandId: CommandId.make(randomUUID()),
        threadId,
        host: reference.host ?? "github.com",
        repository: reference.repository,
        number: reference.number,
        url: prepared.pullRequest.url,
        source: "manual",
      });
      setOpen(false);
      setAttempt(undefined);
      checkoutThreadId.current = undefined;
      if (isCurrent()) onOpenThread(threadId, prepared.isOnPullRequestHead);
    } catch {
      setFailure(message);
    } finally {
      running.current = false;
      setBusy(null);
    }
  }

  if (!open) {
    return (
      <View style={styles.actions}>
        <CapsuleButton
          icon="bubble.left.and.bubble.right"
          title="Open in a thread"
          disabled={!available || busy !== null}
          onPress={() => setOpen(true)}
        />
        {project && !repoMatches && (
          <Text style={{ color: colors.muted }}>
            Checkout requires this pull request’s repository as the project’s origin remote.
          </Text>
        )}
      </View>
    );
  }

  const canCheckout =
    available && !busy && !!resolution.value && !resolution.loading && !resolution.error;
  return (
    <View style={[styles.panel, { backgroundColor: colors.card }]}>
      <Text accessibilityRole="header" style={[styles.heading, { color: colors.text }]}>
        Open in a thread
      </Text>
      {resolution.loading && <ActivityIndicator accessibilityLabel="Resolving pull request" />}
      {resolution.error && (
        <Text accessibilityRole="alert" style={{ color: colors.text }}>
          {resolution.error}
        </Text>
      )}
      {busy && (
        <Text accessibilityLiveRegion="polite" style={{ color: colors.muted }}>
          Preparing {busy === "local" ? "local checkout" : "worktree"}…
        </Text>
      )}
      {failure && (
        <Text accessibilityRole="alert" style={{ color: colors.text }}>
          {failure}
        </Text>
      )}
      <View style={styles.actions}>
        {attempt ? (
          <ThreadActionButton
            label="Open prepared thread"
            disabled={!available || !!busy}
            onPress={() => void openThread(attempt.prepared.worktreePath ? "worktree" : "local")}
          />
        ) : (
          <>
            <ThreadActionButton
              label="Local"
              detail="Switch the main working tree"
              disabled={!canCheckout}
              onPress={() => void openThread("local")}
            />
            <ThreadActionButton
              label="Worktree"
              detail="Use a dedicated Git worktree"
              disabled={!canCheckout}
              onPress={() => void openThread("worktree")}
            />
          </>
        )}
        {resolution.error && (
          <ThreadActionButton
            label="Retry resolution"
            disabled={!available || !!busy}
            onPress={() => setRetry((value) => value + 1)}
          />
        )}
        <ThreadActionButton label="Cancel" disabled={!!busy} onPress={() => setOpen(false)} />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  panel: { padding: spacing.lg, borderRadius: 18, borderCurve: "continuous", gap: spacing.md },
  heading: { fontSize: 16, fontWeight: "600" },
  actions: { gap: spacing.sm },
});
