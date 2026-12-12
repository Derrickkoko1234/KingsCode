// Compact model and reasoning-effort sheets shared by the mobile composers.
import type { ModelSelection, ServerProvider } from "@t3tools/contracts";
import { pickModelSelection } from "@t3tools/shared/model";

import { findReasoningOption, selectedOptionValue, withSelectedOption } from "./newThread.ts";
import { PickerSheet } from "./PickerSheet.tsx";

/** Identifies a model across providers, since two providers can share a model slug. */
function modelKey(selection: ModelSelection): string {
  return JSON.stringify([selection.instanceId, selection.model]);
}

/** Shows the supplied providers' models. Re-selecting a model keeps its current options. */
export function ModelPickerSheet({
  providers,
  selection,
  onSelect,
  onClose,
}: {
  readonly providers: readonly ServerProvider[];
  readonly selection: ModelSelection | null;
  readonly onSelect: (selection: ModelSelection) => void;
  readonly onClose: () => void;
}) {
  const modelsById = new Map<string, ModelSelection>();
  const sections = providers.map((provider) => ({
    title: provider.displayName ?? provider.driver,
    options: provider.models.map((model) => {
      const modelSelection = { instanceId: provider.instanceId, model: model.slug };
      const id = modelKey(modelSelection);
      modelsById.set(id, modelSelection);
      return {
        id,
        title: model.name,
        ...(model.isDefault ? { subtitle: "Default" } : {}),
      };
    }),
  }));

  return (
    <PickerSheet
      title="Model"
      compact
      selectedId={selection ? modelKey(selection) : undefined}
      searchPlaceholder="Search models"
      emptyMessage="No model providers are enabled on this machine."
      sections={sections}
      onSelect={(id) => {
        const model = modelsById.get(id);
        if (model) onSelect(pickModelSelection(selection, model.instanceId, model.model));
      }}
      onClose={onClose}
    />
  );
}

/** Shows the selected model's reasoning choices, if any, and preserves its other options. */
export function EffortPickerSheet({
  provider,
  selection,
  onSelect,
  onClose,
}: {
  readonly provider: Pick<ServerProvider, "models"> | undefined;
  readonly selection: ModelSelection | null;
  readonly onSelect: (selection: ModelSelection) => void;
  readonly onClose: () => void;
}) {
  if (!selection) return null;
  const effort = findReasoningOption(provider, selection.model);
  if (!effort) return null;

  return (
    <PickerSheet
      title={effort.label}
      compact
      selectedId={selectedOptionValue(selection, effort)}
      sections={[
        {
          options: effort.options.map(({ id, label, description }) => ({
            id,
            title: label,
            ...(description ? { subtitle: description } : {}),
          })),
        },
      ]}
      onSelect={(value) => onSelect(withSelectedOption(selection, effort.id, value))}
      onClose={onClose}
    />
  );
}
