import { splitsSurrogatePair } from "@t3tools/shared/assistantCitations";
import { createFileRoute, redirect } from "@tanstack/react-router";

import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

import { BotsPage, type BotsSearch } from "../components/bots/BotsPage";

const sliceParam = (value: string) => value.slice(0, splitsSurrogatePair(value, 200) ? 199 : 200);

const BOT_TABS: ReadonlyArray<string> = ["chat", "items", "activity", "triggers", "settings"];

/** A tab the Bots page knows; anything else in `?tab=` is dropped. */
function isBotTab(value: unknown): value is NonNullable<BotsSearch["tab"]> {
  return typeof value === "string" && BOT_TABS.includes(value);
}

export const Route = createFileRoute("/_chat/bots")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.bots) throw redirect({ to: "/", replace: true });
  },
  validateSearch: (raw: Record<string, unknown>): BotsSearch => ({
    ...(typeof raw.bot === "string" && raw.bot ? { bot: sliceParam(raw.bot) } : {}),
    ...(isBotTab(raw.tab) ? { tab: raw.tab } : {}),
    ...(typeof raw.chat === "string" && raw.chat ? { chat: sliceParam(raw.chat) } : {}),
    ...(typeof raw.item === "string" && raw.item ? { item: sliceParam(raw.item) } : {}),
  }),
  component: BotsPage,
});
