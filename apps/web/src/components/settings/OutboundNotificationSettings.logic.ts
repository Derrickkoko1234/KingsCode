export function isOutboundNotificationUrl(value: string, channel: "gateway" | "webhook"): boolean {
  if (value === "") return true;

  // Match the daemon's authority check before URL parsing removes an empty userinfo marker.
  const authority = value
    .trim()
    .split("://", 2)[1]
    ?.split(/[/\\?#]/, 1)[0];
  if (!authority || authority.includes("@")) return false;

  try {
    const url = new URL(value);
    // Serialization preserves empty query and fragment delimiters.
    if (!url.hostname || url.username || url.password || url.href.includes("#")) return false;
    if (channel === "gateway") {
      return url.protocol === "https:" && url.pathname === "/" && !url.href.includes("?");
    }
    return url.protocol === "http:" || url.protocol === "https:";
  } catch {
    return false;
  }
}
