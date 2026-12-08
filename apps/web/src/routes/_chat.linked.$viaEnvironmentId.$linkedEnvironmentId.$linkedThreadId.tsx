import { EnvironmentId, ThreadId } from "@t3tools/contracts";
import { createFileRoute, redirect } from "@tanstack/react-router";

import { LinkedThreadPage } from "../components/chat/LinkedThreadPage";
import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

// A thread on a linked environment this client is not connected to, read through `viaEnvironmentId`.
// Its params are not named `environmentId` and `threadId`: those mean a thread this client can open.
export const Route = createFileRoute(
  "/_chat/linked/$viaEnvironmentId/$linkedEnvironmentId/$linkedThreadId",
)({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.peerLinks) {
      throw redirect({ to: "/", replace: true });
    }
  },
  component: function LinkedThreadRoute() {
    const params = Route.useParams();
    return (
      <LinkedThreadPage
        viaEnvironmentId={EnvironmentId.make(params.viaEnvironmentId)}
        environmentId={EnvironmentId.make(params.linkedEnvironmentId)}
        threadId={ThreadId.make(params.linkedThreadId)}
      />
    );
  },
});
