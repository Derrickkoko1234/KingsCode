/**
 * Picks a model for a bot together with its reasoning level, using the same pickers the chat
 * box uses, and converts between the UI's `ModelSelection` and the daemon's
 * `TaskModelSelection`. Also names a saved selection for summaries.
 */
import type { TaskModelSelection } from "@kingscode/protocol";
import type {
  ModelSelection,
  ProviderInstanceId,
  ProviderOptionSelection,
} from "@t3tools/contracts";
import { createModelSelection, pickModelSelection } from "@t3tools/shared/model";

import { usePrimarySettings } from "../../hooks/useSettings";
import { getCustomModelOptionsByInstance, selectsPlanAgent } from "../../modelSelection";
import { providerInstanceEntriesFor } from "../../providerInstances";
import { useEnvironmentProviders, usePrimaryEnvironmentId } from "../../state/environments";
import { EMPTY_SERVER_PROVIDERS } from "../../state/server";
import { ProviderModelPicker } from "../chat/ProviderModelPicker";
import { TraitsPicker } from "../chat/TraitsPicker";
import { SETTINGS_PICKER_TRIGGER_CLASSNAME } from "../settings/settingsLayout";
import type { ModelNamer } from "./botStatus.logic";

/** The daemon's selection as the pickers' `ModelSelection`. */
export function modelSelectionFromTask(selection: TaskModelSelection): ModelSelection {
  const options = Array.isArray(selection.options)
    ? (selection.options.filter(
        (option): option is ProviderOptionSelection =>
          option !== null &&
          typeof option === "object" &&
          !Array.isArray(option) &&
          typeof option.id === "string" &&
          (typeof option.value === "string" || typeof option.value === "boolean"),
      ) as ReadonlyArray<ProviderOptionSelection>)
    : null;
  return createModelSelection(
    (selection.instanceId ?? selection.agentId) as ProviderInstanceId,
    selection.model ?? "",
    options,
  );
}

/** The pickers' selection as the daemon's: it keeps the agent under `agentId` too. */
export function taskModelSelection(selection: ModelSelection): TaskModelSelection {
  return {
    agentId: selection.instanceId,
    instanceId: selection.instanceId,
    model: selection.model.length === 0 ? null : selection.model,
    options:
      selection.options === undefined || selection.options.length === 0
        ? null
        : selection.options.map((option) => ({ id: option.id, value: option.value })),
  };
}

/** The installed agents and their models, for the pickers and for naming a selection. */
export function useBotModelChoices() {
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  const providersByEnvironment = useEnvironmentProviders();
  const settings = usePrimarySettings();
  const providers =
    primaryEnvironmentId === null
      ? EMPTY_SERVER_PROVIDERS
      : (providersByEnvironment.get(primaryEnvironmentId) ?? EMPTY_SERVER_PROVIDERS);
  const entries = providerInstanceEntriesFor(providers, settings, null);
  const namer: ModelNamer = {
    agentName: (agentId) =>
      entries.find((entry) => entry.instanceId === agentId)?.displayName ?? null,
    modelName: (agentId, model) => {
      const entry = entries.find((candidate) => candidate.instanceId === agentId);
      const found = entry?.models.find((candidate) => candidate.slug === model);
      return found === undefined ? null : (found.shortName ?? found.name);
    },
  };
  return { primaryEnvironmentId, providers, settings, entries, namer };
}

export function BotModelPicker({
  value,
  onChange,
  disabled = false,
  ariaLabel,
}: {
  readonly value: ModelSelection;
  readonly onChange: (next: ModelSelection) => void;
  readonly disabled?: boolean;
  readonly ariaLabel: string;
}) {
  const { primaryEnvironmentId, providers, settings, entries } = useBotModelChoices();
  const modelOptionsByInstance = getCustomModelOptionsByInstance(
    settings,
    providers,
    value.instanceId,
    value.model,
  );
  const activeEntry = entries.find((entry) => entry.instanceId === value.instanceId);
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <ProviderModelPicker
        environmentId={primaryEnvironmentId}
        activeInstanceId={value.instanceId}
        model={value.model}
        lockedProvider={null}
        instanceEntries={entries}
        modelOptionsByInstance={modelOptionsByInstance}
        isComposerOwned={false}
        disabled={disabled}
        triggerClassName={SETTINGS_PICKER_TRIGGER_CLASSNAME}
        triggerAriaLabel={ariaLabel}
        onInstanceModelChange={(instanceId, model) =>
          onChange(pickModelSelection(value, instanceId, model))
        }
      />
      {activeEntry === undefined ? null : (
        <TraitsPicker
          provider={activeEntry.driverKind}
          instanceId={value.instanceId}
          models={activeEntry.models}
          model={value.model}
          modelOptions={value.options ?? []}
          allowPromptInjectedEffort={false}
          includePlanAgent={selectsPlanAgent(value.options)}
          disabled={disabled}
          triggerClassName={SETTINGS_PICKER_TRIGGER_CLASSNAME}
          onModelOptionsChange={(options) =>
            onChange(createModelSelection(value.instanceId, value.model, options))
          }
        />
      )}
    </div>
  );
}
