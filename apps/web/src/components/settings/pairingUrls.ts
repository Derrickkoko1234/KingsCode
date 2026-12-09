import { buildHostedPairingUrl } from "../../hostedPairing";
import { setPairingTokenOnUrl } from "@t3tools/shared/remote";

/** Builds a pairing link that opens on the selected daemon endpoint. */
export function resolveDesktopPairingUrl(
  endpointUrl: string,
  credential: string,
  alternateRoutes?: readonly string[],
): string {
  const url = new URL(endpointUrl);
  url.pathname = "/pair";
  return setPairingTokenOnUrl(url, credential, alternateRoutes).toString();
}

/** Builds a hosted link when the selected daemon endpoint supports HTTPS. */
export function resolveHostedPairingUrl(
  endpointUrl: string,
  credential: string,
  alternateRoutes: readonly string[] = [],
): string | null {
  const url = new URL(endpointUrl);
  if (url.protocol !== "https:") {
    return null;
  }

  return buildHostedPairingUrl({
    host: endpointUrl,
    token: credential,
    alternateRoutes,
  });
}
