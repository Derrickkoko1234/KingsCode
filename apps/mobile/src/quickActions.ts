import type { Action } from "expo-quick-actions";
import type { Href } from "expo-router";

/**
 * App-icon shortcuts and the screens they open. "Needs Approval" opens the Inbox, whose
 * "Needs your action" section lists pending approvals and questions.
 */
export const quickActions = [
  {
    id: "new-thread",
    title: "New Thread",
    icon: "symbol:square.and.pencil",
    href: "/new-thread",
  },
  {
    id: "needs-approval",
    title: "Needs Approval",
    icon: "symbol:checkmark.shield",
    href: "/(tabs)/(inbox)",
  },
] satisfies (Action & { href: Href })[];

/** Returns the route for a shortcut id, or undefined for an id this build does not know. */
export function resolveQuickActionHref(id: string) {
  return quickActions.find((action) => action.id === id)?.href;
}
