import { createFileRoute, redirect } from "@tanstack/react-router";

import { hasCloudPublicConfig } from "../cloud/publicConfig";
import { ApproveAgentSurface } from "../components/auth/ApproveAgentSurface";
import { isHostedStaticApp } from "../hostedPairing";
import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

export const Route = createFileRoute("/approve-agent")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.cloudRelay || !isHostedStaticApp() || !hasCloudPublicConfig()) {
      throw redirect({ to: "/", replace: true });
    }
  },
  component: ApproveAgentSurface,
});
