/**
 * The template gallery's ordering and wording: the categories it shows and in what order, and
 * how many triggers each template brings. Kept pure so the grouping can be tested without
 * rendering.
 */
import type { BotTemplate, BotTemplateCategory } from "@kingscode/protocol";
import { msg } from "gt-react";

import { m, type MessageResolver } from "../../i18n/messages";

/** The gallery's categories, in the order it shows them — everyday helpers first. */
export const TEMPLATE_CATEGORY_ORDER: ReadonlyArray<BotTemplateCategory> = [
  "personal",
  "planning",
  "coding",
  "releases",
];

/** One category's templates, under the heading that names it. */
export interface BotTemplateGroup {
  readonly category: BotTemplateCategory;
  readonly templates: ReadonlyArray<BotTemplate>;
}

/** A category's heading in the gallery. */
export function templateCategoryLabel(
  category: BotTemplateCategory,
  resolve: MessageResolver = m,
): string {
  switch (category) {
    case "coding":
      return resolve(msg("Coding", { $context: "a group of bot templates" }));
    case "releases":
      return resolve(msg("Releases", { $context: "a group of bot templates" }));
    case "planning":
      return resolve(msg("Planning", { $context: "a group of bot templates" }));
    case "personal":
      return resolve(msg("Personal", { $context: "a group of bot templates" }));
  }
}

/** Group templates by category in gallery order, leaving out categories that have none. */
export function groupBotTemplates(
  templates: ReadonlyArray<BotTemplate>,
): ReadonlyArray<BotTemplateGroup> {
  const groups: BotTemplateGroup[] = [];
  for (const category of TEMPLATE_CATEGORY_ORDER) {
    const inCategory = templates.filter((template) => template.category === category);
    if (inCategory.length > 0) groups.push({ category, templates: inCategory });
  }
  return groups;
}

/** How many triggers a template creates: its schedules and its event triggers together. */
export function templateTriggerCount(template: BotTemplate): number {
  return template.schedules.length + template.eventTriggers.length;
}
