import { isPairingLink } from "../src/routes.ts";

/** Keeps pairing credentials and share wake-up links out of Router state. */
export function redirectSystemPath({
  path,
  initial,
}: {
  readonly path: string;
  readonly initial: boolean;
}): string | null {
  // Expo Linking still delivers the wake-up URL to the share provider.
  if (path.startsWith("kingscode://dataUrl=kingscodeShareKey")) return initial ? "/" : null;
  return isPairingLink(path) ? "/pair" : path;
}
