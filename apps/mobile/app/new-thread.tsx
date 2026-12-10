// Starts a thread from the phone, laid out like T3 Code's new-task screen: an empty page with
// the message field at the bottom and chips above it for the machine, project, model, effort and
// workspace. Sending launches the thread and its first message, then opens it.
import {
  CommandId,
  MessageId,
  ThreadId,
  type ModelSelection,
  type ServerConfig,
  type ThreadEnvMode,
  type VcsListRefsResult,
} from "@t3tools/contracts";
import { resolveSendEnvMode } from "@t3tools/shared/projectSettings";
import { randomUUID } from "expo-crypto";
import * as Haptics from "expo-haptics";
import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useHeaderHeight } from "expo-router/react-navigation";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  KeyboardAvoidingView,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { SafeAreaView } from "react-native-safe-area-context";

import { spacing, useBrowserColors, withAlpha } from "../src/browserRows.tsx";
import { useMobileEnvironments } from "../src/mobileEnvironments.tsx";
import {
  buildLaunchThreadInput,
  findReasoningOption,
  resolveThreadDefaults,
  selectableProviders,
  selectedOptionValue,
  withSelectedOption,
} from "../src/newThread.ts";
import { PickerSheet, type PickerSection } from "../src/PickerSheet.tsx";
import { CircleButton, ComposerSurface } from "../src/threadComposerView.tsx";

type Picker = "machine" | "project" | "model" | "effort" | "branch";

const BRANCH_LIST_LIMIT = 100;

export default function NewThreadScreen() {
  const params = useLocalSearchParams<{ environmentId?: string; projectId?: string }>();
  const router = useRouter();
  const colors = useBrowserColors();
  const headerHeight = useHeaderHeight();
  const { environments, connections } = useMobileEnvironments();

  const [environmentId, setEnvironmentId] = useState(
    () =>
      params.environmentId ??
      environments.find(({ id }) => connections[id]?.threadSession)?.id ??
      environments[0]?.id,
  );
  const connection = environmentId ? connections[environmentId] : undefined;
  const session = connection?.threadSession;
  const projects = useMemo(
    () =>
      (connection?.shell?.projects ?? [])
        .filter((project) => !project.archivedAt)
        .sort((a, b) => Number(Boolean(b.pinnedAt)) - Number(Boolean(a.pinnedAt))),
    [connection?.shell?.projects],
  );
  const [chosenProjectId, setChosenProjectId] = useState(params.projectId);
  const project = projects.find(({ id }) => id === chosenProjectId) ?? projects[0];

  const [config, setConfig] = useState<ServerConfig>();
  useEffect(() => {
    if (!session) return;
    let isCurrent = true;
    session.pullRequests.getServerConfig().then(
      (next) => {
        if (isCurrent) setConfig(next);
      },
      () => {
        if (isCurrent) setConfig(undefined);
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [session]);

  const defaults = useMemo(
    () => (config && project ? resolveThreadDefaults(config, project, Date.now()) : undefined),
    [config, project],
  );
  // Choices reset when the machine or project changes, since both decide what is available.
  const choiceScope = `${environmentId}:${project?.id}`;
  const [overrides, setOverrides] = useState<{
    readonly scope: string;
    readonly selection?: ModelSelection;
    readonly envMode?: ThreadEnvMode;
    readonly baseBranch?: string;
  }>({ scope: choiceScope });
  const current = overrides.scope === choiceScope ? overrides : { scope: choiceScope };
  const selection = current.selection ?? defaults?.selection ?? null;
  const choose = (next: Omit<typeof overrides, "scope">) =>
    setOverrides({ ...current, ...next, scope: choiceScope });

  const [refs, setRefs] = useState<{ readonly cwd: string; readonly result?: VcsListRefsResult }>();
  const cwd = project?.workspaceRoot;
  useEffect(() => {
    if (!session || !cwd) return;
    let isCurrent = true;
    setRefs({ cwd });
    session.listRefs({ cwd, refKind: "local", limit: BRANCH_LIST_LIMIT }).then(
      (result) => {
        if (isCurrent) setRefs({ cwd, result });
      },
      () => {
        // A folder that is not a Git repository simply offers no worktree.
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [session, cwd]);
  const refResult = refs?.cwd === cwd ? refs?.result : undefined;
  const isGitRepo = refResult?.isRepo ?? false;
  const envMode = resolveSendEnvMode({
    requestedEnvMode: current.envMode ?? defaults?.envMode ?? "local",
    isGitRepo,
  });
  const currentBranch = refResult?.refs.find((ref) => ref.current)?.name;
  const baseBranch =
    current.baseBranch ??
    currentBranch ??
    refResult?.refs.find((ref) => ref.isDefault)?.name ??
    null;

  const providers = useMemo(
    () => (config && project ? selectableProviders(config, project) : []),
    [config, project],
  );
  const provider = providers.find(({ instanceId }) => instanceId === selection?.instanceId);
  const model = provider?.models.find(({ slug }) => slug === selection?.model);
  const effort = selection ? findReasoningOption(provider, selection.model) : undefined;
  const effortValue = selection && effort ? selectedOptionValue(selection, effort) : undefined;

  const [draft, setDraft] = useState("");
  const [isSending, setIsSending] = useState(false);
  const [error, setError] = useState<string>();
  const [picker, setPicker] = useState<Picker>();
  const sending = useRef(false);

  const blockedReason = !environmentId
    ? "Connect a computer to start a thread."
    : !session
      ? "Waiting for this machine to connect…"
      : !project
        ? connection?.shell
          ? "This machine has no projects yet. Add one in KingsCode on the computer."
          : "Loading projects…"
        : !config
          ? "Loading models…"
          : !selection
            ? "Enable a model provider on this machine to start a thread."
            : undefined;

  async function send() {
    if (sending.current || blockedReason || !session || !project || !selection || !defaults) {
      return;
    }
    const threadId = ThreadId.make(randomUUID());
    const launch = buildLaunchThreadInput({
      commandId: CommandId.make(randomUUID()),
      threadId,
      messageId: MessageId.make(randomUUID()),
      projectId: project.id,
      text: draft,
      modelSelection: selection,
      runtimeMode: defaults.runtimeMode,
      envMode,
      baseBranch,
    });
    if (!launch || !environmentId) return;
    sending.current = true;
    setIsSending(true);
    setError(undefined);
    try {
      const result = await session.launchThread(launch);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      router.dismiss();
      router.push({
        pathname: "/thread/[environmentId]/[threadId]",
        params: { environmentId, threadId: result.threadId },
      });
    } catch (failure) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setError(failure instanceof Error ? failure.message : "Could not start the thread.");
    } finally {
      sending.current = false;
      setIsSending(false);
    }
  }

  const pickerSheet = (() => {
    switch (picker) {
      case "machine":
        return (
          <PickerSheet
            title="Machine"
            selectedId={environmentId}
            sections={[
              {
                options: environments.map(({ id, label }) => ({
                  id,
                  title: label,
                  subtitle: connections[id]?.threadSession ? "Online" : "Offline",
                  icon: "desktopcomputer",
                  disabled: !connections[id]?.threadSession,
                })),
              },
            ]}
            onSelect={(id) => {
              setEnvironmentId(id);
              setChosenProjectId(undefined);
            }}
            onClose={() => setPicker(undefined)}
          />
        );
      case "project":
        return (
          <PickerSheet
            title="Project"
            selectedId={project?.id}
            searchPlaceholder="Search projects"
            emptyMessage="This machine has no projects yet."
            sections={[
              {
                options: projects.map(({ id, title, workspaceRoot }) => ({
                  id,
                  title,
                  subtitle: workspaceRoot,
                  icon: "folder",
                })),
              },
            ]}
            onSelect={setChosenProjectId}
            onClose={() => setPicker(undefined)}
          />
        );
      case "model":
        return (
          <PickerSheet
            title="Model"
            selectedId={selection ? modelKey(selection) : undefined}
            searchPlaceholder="Search models"
            emptyMessage="No model providers are enabled on this machine."
            sections={providers.map((candidate): PickerSection => ({
              title: candidate.displayName ?? candidate.driver,
              options: candidate.models.map((option) => ({
                id: modelKey({ instanceId: candidate.instanceId, model: option.slug }),
                title: option.name,
                ...(option.isDefault ? { subtitle: "Default" } : {}),
              })),
            }))}
            onSelect={(id) => {
              const [instanceId, slug] = JSON.parse(id) as [string, string];
              const next = providers.find((candidate) => candidate.instanceId === instanceId);
              // Options such as effort belong to one model, so a new model starts from its own.
              if (next) choose({ selection: { instanceId: next.instanceId, model: slug } });
            }}
            onClose={() => setPicker(undefined)}
          />
        );
      case "effort":
        return effort && selection ? (
          <PickerSheet
            title={effort.label}
            selectedId={effortValue}
            sections={[
              {
                options: effort.options.map(({ id, label, description }) => ({
                  id,
                  title: label,
                  ...(description ? { subtitle: description } : {}),
                })),
              },
            ]}
            onSelect={(value) =>
              choose({ selection: withSelectedOption(selection, effort.id, value) })
            }
            onClose={() => setPicker(undefined)}
          />
        ) : null;
      case "branch":
        return (
          <PickerSheet
            title="Start from branch"
            selectedId={baseBranch ?? undefined}
            searchPlaceholder="Search branches"
            emptyMessage="No branches found."
            sections={[
              {
                options: (refResult?.refs ?? []).map((ref) => ({
                  id: ref.name,
                  title: ref.name,
                  ...(ref.current
                    ? { subtitle: "Current branch" }
                    : ref.isDefault
                      ? { subtitle: "Default branch" }
                      : {}),
                })),
              },
            ]}
            onSelect={(name) => choose({ baseBranch: name })}
            onClose={() => setPicker(undefined)}
          />
        );
      default:
        return null;
    }
  })();

  const environmentLabel = environments.find(({ id }) => id === environmentId)?.label;
  const canSend = !blockedReason && !isSending && draft.trim() !== "";
  return (
    <SafeAreaView
      edges={["bottom", "left", "right"]}
      style={[styles.screen, { backgroundColor: colors.background }]}
    >
      <Stack.Toolbar placement="left">
        <Stack.Toolbar.Button
          icon="xmark"
          accessibilityLabel="Cancel"
          onPress={() => router.back()}
        />
      </Stack.Toolbar>
      <KeyboardAvoidingView
        behavior={Platform.OS === "ios" ? "padding" : undefined}
        keyboardVerticalOffset={headerHeight}
        style={styles.screen}
      >
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          keyboardDismissMode="interactive"
          keyboardShouldPersistTaps="handled"
          contentContainerStyle={styles.hero}
        >
          <View style={[styles.heroIcon, { backgroundColor: withAlpha(colors.accent, 0.14) }]}>
            <SymbolView name="sparkles" size={26} weight="semibold" tintColor={colors.accent} />
          </View>
          <Text style={[styles.heroTitle, { color: colors.text }]}>What should we work on?</Text>
          <Text style={[styles.heroSubtitle, { color: colors.muted }]}>
            {project && environmentLabel
              ? `In ${project.title} on ${environmentLabel}`
              : (blockedReason ?? "")}
          </Text>
        </ScrollView>

        <View style={styles.bottom}>
          {(error || (blockedReason && project)) && (
            <Text
              accessibilityRole={error ? "alert" : undefined}
              style={[styles.notice, { color: error ? colors.danger : colors.muted }]}
            >
              {error ?? blockedReason}
            </Text>
          )}
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            keyboardShouldPersistTaps="handled"
            contentContainerStyle={styles.chips}
          >
            {environments.length > 1 && (
              <Chip
                icon="desktopcomputer"
                label={environmentLabel ?? "Machine"}
                accessibilityLabel={`Machine: ${environmentLabel ?? "none"}`}
                onPress={() => setPicker("machine")}
              />
            )}
            <Chip
              icon="folder"
              label={project?.title ?? "Project"}
              accessibilityLabel={`Project: ${project?.title ?? "none"}`}
              disabled={projects.length === 0}
              onPress={() => setPicker("project")}
            />
            <Chip
              icon="cpu"
              label={model?.shortName ?? model?.name ?? selection?.model ?? "Model"}
              accessibilityLabel={`Model: ${model?.name ?? selection?.model ?? "none"}`}
              disabled={providers.length === 0}
              onPress={() => setPicker("model")}
            />
            {effort && (
              <Chip
                icon="gauge.with.dots.needle.50percent"
                label={effort.options.find(({ id }) => id === effortValue)?.label ?? effort.label}
                accessibilityLabel={`${effort.label}: ${effortValue ?? "default"}`}
                onPress={() => setPicker("effort")}
              />
            )}
            {isGitRepo && (
              <Chip
                icon={envMode === "worktree" ? "arrow.triangle.branch" : "laptopcomputer"}
                label={envMode === "worktree" ? "New worktree" : "Local"}
                accessibilityLabel={
                  envMode === "worktree" ? "Workspace: new worktree" : "Workspace: local checkout"
                }
                accessibilityHint={
                  envMode === "worktree"
                    ? "Switches to the project's checkout"
                    : "Switches to a new Git worktree"
                }
                showChevron={false}
                onPress={() => choose({ envMode: envMode === "worktree" ? "local" : "worktree" })}
              />
            )}
            {isGitRepo && envMode === "worktree" && (
              <Chip
                icon="point.topleft.down.to.point.bottomright.curvepath"
                label={baseBranch ?? "Branch"}
                accessibilityLabel={`Start from branch: ${baseBranch ?? "none"}`}
                onPress={() => setPicker("branch")}
              />
            )}
          </ScrollView>
          <View style={styles.composer}>
            <ComposerSurface>
              <TextInput
                accessibilityLabel="First message"
                autoFocus
                multiline
                editable={!isSending}
                placeholder="Describe a task"
                placeholderTextColor={colors.muted}
                value={draft}
                onChangeText={setDraft}
                style={[styles.input, { color: colors.text }]}
              />
              <CircleButton
                icon="arrow.up"
                accessibilityLabel="Start thread"
                color={colors.accent}
                disabled={!canSend}
                isLoading={isSending}
                onPress={() => void send()}
              />
            </ComposerSurface>
          </View>
        </View>
      </KeyboardAvoidingView>
      {pickerSheet}
    </SafeAreaView>
  );
}

/** Identifies a model across providers, since two providers can share a model slug. */
function modelKey(selection: Pick<ModelSelection, "instanceId" | "model">) {
  return JSON.stringify([selection.instanceId, selection.model]);
}

/** A tappable capsule above the message field, like T3 Code's composer context controls. */
function Chip({
  icon,
  label,
  accessibilityLabel,
  accessibilityHint,
  disabled = false,
  showChevron = true,
  onPress,
}: {
  readonly icon: SFSymbol;
  readonly label: string;
  readonly accessibilityLabel: string;
  readonly accessibilityHint?: string;
  readonly disabled?: boolean;
  readonly showChevron?: boolean;
  readonly onPress: () => void;
}) {
  const colors = useBrowserColors();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityHint={accessibilityHint}
      accessibilityState={{ disabled }}
      disabled={disabled}
      onPress={onPress}
      hitSlop={{ top: 6, bottom: 6 }}
      style={({ pressed }) => [
        styles.chip,
        { backgroundColor: pressed ? colors.raised : colors.card, opacity: disabled ? 0.5 : 1 },
      ]}
    >
      <SymbolView name={icon} size={13} weight="medium" tintColor={colors.muted} />
      <Text numberOfLines={1} style={[styles.chipLabel, { color: colors.text }]}>
        {label}
      </Text>
      {showChevron && (
        <SymbolView name="chevron.down" size={9} weight="bold" tintColor={colors.muted} />
      )}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1 },
  hero: {
    flexGrow: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: spacing.sm,
    paddingHorizontal: spacing.xl,
    paddingVertical: spacing.xxl,
  },
  heroIcon: {
    width: 56,
    height: 56,
    borderRadius: 18,
    borderCurve: "continuous",
    alignItems: "center",
    justifyContent: "center",
    marginBottom: spacing.sm,
  },
  heroTitle: { fontSize: 22, fontWeight: "700", textAlign: "center" },
  heroSubtitle: { fontSize: 15, textAlign: "center" },
  bottom: { gap: spacing.sm, paddingTop: spacing.sm },
  notice: { fontSize: 13, paddingHorizontal: spacing.xl },
  chips: { gap: spacing.sm, paddingHorizontal: spacing.md },
  chip: {
    maxWidth: 220,
    height: 32,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    paddingHorizontal: spacing.md,
    borderRadius: 16,
  },
  chipLabel: { flexShrink: 1, fontSize: 14, fontWeight: "500" },
  composer: { paddingHorizontal: spacing.md, paddingBottom: spacing.sm },
  input: {
    flex: 1,
    minHeight: 32,
    maxHeight: 160,
    paddingTop: 7,
    paddingBottom: 7,
    fontSize: 16,
    lineHeight: 21,
  },
});
