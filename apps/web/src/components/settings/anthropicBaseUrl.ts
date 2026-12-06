import type { useGT } from "gt-react";

/**
 * Where an `ANTHROPIC_BASE_URL` override is set, from `EnvHealth.anthropicBaseUrl.source`:
 * the `env` block of a user-level Claude Code settings file, or the login environment.
 */
export function anthropicBaseUrlLocation(source: string, gt: ReturnType<typeof useGT>): string {
  if (source === "user") return "~/.claude/settings.json";
  if (source === "user_local") return "~/.claude/settings.local.json";
  return gt("your login environment");
}
