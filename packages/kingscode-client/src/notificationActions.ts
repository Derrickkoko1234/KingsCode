/**
 * Normalizes a notification link, accepting only HTTP and HTTPS destinations, so an `open_url`
 * action can never hand the browser or OS a `javascript:` or other scheme URL.
 */
export function httpUrlOrNull(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "http:" || url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}
