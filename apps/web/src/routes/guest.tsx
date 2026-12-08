import { createFileRoute, redirect } from "@tanstack/react-router";

import { GuestPage } from "../components/guest/GuestPage";
import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

export const Route = createFileRoute("/guest")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.guestLinks) {
      throw redirect({ to: "/", replace: true });
    }
  },
  component: GuestPage,
});
