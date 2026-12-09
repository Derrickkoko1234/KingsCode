import { isPairingLink } from "../src/routes.ts";

/** Keeps the pairing credential out of Router state. Expo Linking still receives the raw URL. */
export function redirectSystemPath({ path }: { readonly path: string }): string {
  return isPairingLink(path) ? "/pair" : path;
}
