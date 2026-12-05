/**
 * How a notification's level looks: the icon and the color the inbox and native presentation
 * both use, so a level reads the same everywhere.
 */
import type { NotificationLevel } from "@kingscode/protocol";
import { CircleAlertIcon, CircleCheckIcon, InfoIcon, TriangleAlertIcon } from "lucide-react";

import { cn } from "../../lib/utils";

const LEVEL_ICONS = {
  info: InfoIcon,
  success: CircleCheckIcon,
  attention: TriangleAlertIcon,
  error: CircleAlertIcon,
} as const;

const LEVEL_COLORS: Readonly<Record<NotificationLevel, string>> = {
  info: "text-info-foreground",
  success: "text-success-foreground",
  attention: "text-warning-foreground",
  error: "text-destructive-foreground",
};

export function NotificationLevelIcon({
  level,
  className,
}: {
  level: NotificationLevel;
  className?: string;
}) {
  const Icon = LEVEL_ICONS[level];
  return <Icon aria-hidden className={cn("size-3.5 shrink-0", LEVEL_COLORS[level], className)} />;
}
