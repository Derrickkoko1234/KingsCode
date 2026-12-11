// Pure helpers for starting a thread from the phone: the project's default model, the providers
// a project may use, a model's reasoning effort choices, and the `launchThread` request itself.
import { deriveThreadTitleSeed } from "@t3tools/client-runtime/operations/threadTitle";
import {
  DEFAULT_MODEL_BY_PROVIDER,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  resolveProjectProviderInstanceEnabled,
  type CommandId,
  type MessageId,
  type ModelSelection,
  type OrchestrationProjectShell,
  type OrchestrationV2ThreadLaunchInput,
  type RuntimeMode,
  type SelectProviderOptionDescriptor,
  type ServerConfig,
  type ServerProvider,
  type ThreadEnvMode,
  type ThreadId,
  type VcsRef,
} from "@t3tools/contracts";
import { ATTACHMENT_ONLY_BOOTSTRAP_PROMPT } from "@t3tools/shared/composerContextReferences";
import { resolveProjectSettings } from "@t3tools/shared/projectSettings";
import { resolveNewThreadModelSelection } from "@t3tools/shared/usageLimits";

import { composerAttachmentContext, type ComposerMessageAttachment } from "./threadComposer.ts";

// The ids providers use for their reasoning control, in the order desktop's effort label reads them.
const REASONING_OPTION_IDS = [
  "reasoningEffort",
  "effort",
  "reasoning",
  "variant",
  "reasoning_effort",
  "thinking_level",
  "thought_level",
];

/** Providers this project can start a thread with: enabled, reachable and allowed for the project. */
export function selectableProviders(
  config: Pick<ServerConfig, "providers" | "settings">,
  project: Pick<OrchestrationProjectShell, "id">,
): ServerProvider[] {
  return config.providers.filter(
    (provider) =>
      provider.enabled &&
      provider.availability !== "unavailable" &&
      provider.status !== "error" &&
      resolveProjectProviderInstanceEnabled(config.settings, project.id, provider.instanceId),
  );
}

/**
 * The model, runtime mode and workspace mode a new thread in `project` starts with. Follows the
 * default model order in web's providerInstances.ts. `selection` is null when no provider is usable.
 */
export function resolveThreadDefaults(
  config: Pick<ServerConfig, "providers" | "settings">,
  project: OrchestrationProjectShell,
  nowMs: number,
): {
  readonly selection: ModelSelection | null;
  readonly runtimeMode: RuntimeMode;
  readonly envMode: ThreadEnvMode;
} {
  const { settings: projectSettings } = resolveProjectSettings(
    config.settings,
    project.id,
    project,
  );
  const selectable = selectableProviders(config, project);
  const provider = selectable.find((candidate) => candidate.status === "ready") ?? selectable[0];
  const model =
    provider?.models.find((candidate) => candidate.isDefault && !candidate.isCustom)?.slug ??
    provider?.models.find((candidate) => !candidate.isCustom)?.slug ??
    provider?.models[0]?.slug ??
    (provider && DEFAULT_MODEL_BY_PROVIDER[provider.driver]);
  const { selection } = resolveNewThreadModelSelection({
    defaultSelection:
      projectSettings.defaultModelSelection ??
      (provider && model ? { instanceId: provider.instanceId, model } : null),
    fallbackSelection: projectSettings.fallbackModelSelection,
    providers: config.providers,
    settings: config.settings,
    projectId: project.id,
    now: nowMs,
  });
  return {
    selection,
    runtimeMode: projectSettings.defaultRuntimeMode,
    envMode: projectSettings.defaultThreadEnvMode ?? "local",
  };
}

/** The select option a model uses for reasoning effort, if it offers one. */
export function findReasoningOption(
  provider: Pick<ServerProvider, "models"> | undefined,
  modelSlug: string,
): SelectProviderOptionDescriptor | undefined {
  const descriptors = (
    provider?.models.find((model) => model.slug === modelSlug)?.capabilities?.optionDescriptors ??
    []
  ).filter((descriptor) => descriptor.type === "select");
  return (
    descriptors.find((descriptor) => descriptor.role === "reasoning") ??
    REASONING_OPTION_IDS.map((id) => descriptors.find((descriptor) => descriptor.id === id)).find(
      (descriptor) => descriptor !== undefined,
    )
  );
}

/** The chosen value of one option, falling back to the option's own default choice. */
export function selectedOptionValue(
  selection: ModelSelection,
  descriptor: SelectProviderOptionDescriptor,
): string | undefined {
  const chosen = selection.options?.find(({ id }) => id === descriptor.id)?.value;
  if (typeof chosen === "string") return chosen;
  return descriptor.currentValue ?? descriptor.options.find((choice) => choice.isDefault)?.id;
}

/** Returns `selection` with option `id` set to `value`, keeping its other options. */
export function withSelectedOption(
  selection: ModelSelection,
  id: string,
  value: string,
): ModelSelection {
  return {
    ...selection,
    options: [...(selection.options ?? []).filter((option) => option.id !== id), { id, value }],
  };
}

/** Builds the desktop composer's `launchThread` request for a new thread and its first message. */
export function buildLaunchThreadInput(input: {
  readonly commandId: CommandId;
  readonly threadId: ThreadId;
  readonly messageId: MessageId;
  readonly projectId: OrchestrationProjectShell["id"];
  readonly text: string;
  readonly attachments?: readonly ComposerMessageAttachment[];
  readonly modelSelection: ModelSelection;
  readonly runtimeMode: RuntimeMode;
  readonly envMode: ThreadEnvMode;
  /** For a new worktree: the branch it starts from. Ignored for the local checkout. */
  readonly baseBranch: VcsRef["name"] | null;
}): OrchestrationV2ThreadLaunchInput | null {
  const { attachments = [] } = input;
  const text = input.text.trim();
  if (!text && attachments.length === 0) return null;
  const context = composerAttachmentContext(attachments);
  // A worktree needs a base; without one the thread starts in the project's checkout as it is.
  const workspaceStrategy =
    input.envMode === "worktree" && input.baseBranch
      ? { type: "worktree" as const, baseRef: input.baseBranch }
      : { type: "root" as const };
  return {
    commandId: input.commandId,
    creationSource: "mobile",
    threadId: input.threadId,
    projectId: input.projectId,
    title: deriveThreadTitleSeed({ text, attachments }),
    generateTitle: true,
    modelSelection: input.modelSelection,
    runtimeMode: input.runtimeMode,
    interactionMode: DEFAULT_PROVIDER_INTERACTION_MODE,
    workspaceStrategy,
    initialMessage: {
      messageId: input.messageId,
      text: text || ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
      attachments,
      ...(context === undefined ? {} : { context }),
    },
  };
}
