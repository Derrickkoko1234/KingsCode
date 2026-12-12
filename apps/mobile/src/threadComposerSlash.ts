// The mobile composer's leading slash token and provider-backed suggestions.
import {
  composerSlashItemInsertion,
  extendReplacementRangeForTrailingSpace,
  searchSlashCommandItems,
  type ComposerSlashMenuItem,
} from "@t3tools/client-runtime/composer-slash-commands";
import {
  getProviderSkillsForSlashMenu,
  getProviderSlashCommandsForSlashMenu,
  resolveProviderSkillsForCwd,
  resolveProviderSlashCommandsForCwd,
} from "@t3tools/client-runtime/providerSkills";
import type { ServerProvider } from "@t3tools/contracts";
import { detectComposerTrigger, replaceTextRange } from "@t3tools/shared/composerTrigger";

/** Finds a command at the start of the draft, leaving arguments and paths intact. */
export function leadingSlashTrigger(text: string) {
  const firstSpace = text.search(/\s/u);
  const trigger = detectComposerTrigger(text, firstSpace === -1 ? text.length : firstSpace);
  return trigger?.kind === "slash-command" && trigger.rangeStart === 0 ? trigger : null;
}

/** Builds the KingsCode slash list for this workspace and ranks it with the web search. */
export function findComposerSlashItems(input: {
  readonly provider: ServerProvider | undefined;
  readonly cwd: string | undefined;
  readonly showSkills: boolean;
  readonly canCompact: boolean;
  readonly query: string;
}): ComposerSlashMenuItem[] {
  const { provider, cwd, showSkills, canCompact, query } = input;
  const items: ComposerSlashMenuItem[] = [
    {
      id: "slash:model",
      type: "slash-command",
      command: "model",
      label: "/model",
      description: "Switch response model for this thread",
    },
  ];
  if (provider) {
    const skills = getProviderSkillsForSlashMenu(
      resolveProviderSkillsForCwd(provider, cwd),
      showSkills,
    );
    const commands = getProviderSlashCommandsForSlashMenu(
      resolveProviderSlashCommandsForCwd(provider, cwd),
      skills,
    );
    for (const command of commands) {
      if (command.name === "compact" && !canCompact) continue;
      items.push({
        id: `provider-slash-command:${command.name}`,
        type: "provider-slash-command",
        provider: provider.driver,
        command,
        label: `/${command.name}`,
        description: command.description ?? command.input?.hint ?? "Run provider command",
      });
    }
    for (const skill of skills) {
      items.push({
        id: `skill:${skill.name}`,
        type: "skill",
        provider: provider.driver,
        skill,
        label: `/skill:${skill.name}`,
        description:
          skill.shortDescription ??
          skill.description ??
          (skill.scope ? `${skill.scope} skill` : ""),
      });
    }
  }
  return searchSlashCommandItems(items, query);
}

/** Replaces the leading query, or inserts at the start when the menu was opened by button. */
export function applyComposerSlashItem(text: string, item: ComposerSlashMenuItem) {
  const rangeEnd = leadingSlashTrigger(text)?.rangeEnd ?? 0;
  const replacement = item.type === "slash-command" ? "" : composerSlashItemInsertion(item);
  return replaceTextRange(
    text,
    0,
    extendReplacementRangeForTrailingSpace(text, rangeEnd, replacement),
    replacement,
  );
}
