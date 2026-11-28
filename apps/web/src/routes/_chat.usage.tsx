import { createFileRoute, redirect } from "@tanstack/react-router";

import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

import { UsagePage } from "../components/usage/UsagePage";

export const Route = createFileRoute("/_chat/usage")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.usage) throw redirect({ to: "/", replace: true });
  },
  component: UsagePage,
});
