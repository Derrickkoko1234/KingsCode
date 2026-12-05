import { splitsSurrogatePair } from "@t3tools/shared/assistantCitations";
import { createFileRoute, redirect } from "@tanstack/react-router";

import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

import { type BotTab, BotsPage, type BotsSearch } from "../components/bots/BotsPage";

const sliceParam = (value: string) => value.slice(0, splitsSurrogatePair(value, 200) ? 199 : 200);

/** The tab each `?tab=` value opens; links from before the redesign still land somewhere sensible. */
const BOT_TABS: Readonly<Record<string, BotTab>> = {
  overview: "overview",
  chat: "chat",
  setup: "setup",
  items: "overview",
  activity: "overview",
  triggers: "setup",
  settings: "setup",
};

/** The tab a `?tab=` value opens; anything unknown is dropped. */
function botTab(value: unknown): BotTab | null {
  return typeof value === "string" ? (BOT_TABS[value] ?? null) : null;
}

export const Route = createFileRoute("/_chat/bots")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.bots) throw redirect({ to: "/", replace: true });
  },
  validateSearch: (raw: Record<string, unknown>): BotsSearch => {
    const tab = botTab(raw.tab);
    // A legacy `?tab=triggers` meant the schedule section of Setup.
    const section =
      typeof raw.section === "string" && raw.section
        ? sliceParam(raw.section)
        : raw.tab === "triggers"
          ? "schedule"
          : null;
    return {
      ...(typeof raw.bot === "string" && raw.bot ? { bot: sliceParam(raw.bot) } : {}),
      ...(tab === null ? {} : { tab }),
      ...(section === null ? {} : { section }),
      ...(typeof raw.chat === "string" && raw.chat ? { chat: sliceParam(raw.chat) } : {}),
      ...(typeof raw.item === "string" && raw.item ? { item: sliceParam(raw.item) } : {}),
    };
  },
  component: BotsPage,
});
