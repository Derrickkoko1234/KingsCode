import { createFileRoute, redirect } from "@tanstack/react-router";

import { KINGSCODE_SUPPORTS } from "../kingsCodeFeatures";

import { IssuesPage } from "../components/issue/IssuesPage";
import { issuesSearchFromUrl } from "../components/issue/issuesSearch.logic";

export const Route = createFileRoute("/_chat/issues")({
  beforeLoad: () => {
    if (!KINGSCODE_SUPPORTS.pullRequests) throw redirect({ to: "/", replace: true });
  },
  validateSearch: issuesSearchFromUrl,
  component: IssuesPage,
});
