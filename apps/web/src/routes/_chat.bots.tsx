import { splitsSurrogatePair } from "@t3tools/shared/assistantCitations";
import { createFileRoute, redirect } from "@tanstack/react-router";

import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

import { BotsPage, type BotsSearch } from "../components/bots/BotsPage";

const sliceParam = (value: string) => value.slice(0, splitsSurrogatePair(value, 200) ? 199 : 200);

export const Route = createFileRoute("/_chat/bots")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.bots) throw redirect({ to: "/", replace: true });
  },
  validateSearch: (raw: Record<string, unknown>): BotsSearch => ({
    ...(typeof raw.bot === "string" && raw.bot ? { bot: sliceParam(raw.bot) } : {}),
    ...(raw.tab === "chat" || raw.tab === "activity" || raw.tab === "settings"
      ? { tab: raw.tab }
      : {}),
    ...(typeof raw.chat === "string" && raw.chat ? { chat: sliceParam(raw.chat) } : {}),
  }),
  component: BotsPage,
});
