import type { Action } from "expo-quick-actions";
import type { Href } from "expo-router";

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

export function resolveQuickActionHref(id: string) {
  return quickActions.find((action) => action.id === id)?.href;
}
