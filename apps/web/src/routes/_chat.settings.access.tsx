import { createFileRoute, redirect } from "@tanstack/react-router";
import { ConnectionsSettings } from "../components/settings/ConnectionsSettings";
import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

function SettingsAccessRoute() {
  return <ConnectionsSettings view="access" />;
}

export const Route = createFileRoute("/_chat/settings/access")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.remoteAccess) {
      throw redirect({ to: "/settings/general", replace: true });
    }
  },
  component: SettingsAccessRoute,
});
