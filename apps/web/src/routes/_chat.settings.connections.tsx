import { createFileRoute, redirect } from "@tanstack/react-router";
import { ConnectionsSettings } from "../components/settings/ConnectionsSettings";
import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

function SettingsConnectionsRoute() {
  return <ConnectionsSettings view="environments" />;
}

export const Route = createFileRoute("/_chat/settings/connections")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.remoteAccess) {
      throw redirect({ to: "/settings/general", replace: true });
    }
  },
  component: SettingsConnectionsRoute,
});
