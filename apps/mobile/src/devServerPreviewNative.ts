// Binds the optional native preview relay. Builds without the module keep the daemon path proxy.
import { requireOptionalNativeModule } from "expo";

import {
  openNativePreviewRelay,
  type NativePreviewRelay,
  type NativePreviewRelayInput,
} from "./devServerPreviewTunnel.ts";

const nativePreviewRelay = requireOptionalNativeModule<NativePreviewRelay>("PreviewTunnel");

export const hasNativePreviewRelay = Boolean(nativePreviewRelay);

/** Opens a loopback relay for one preview tunnel, or resolves null to keep the path proxy. */
export function openNativePreviewTunnel(input: NativePreviewRelayInput) {
  return openNativePreviewRelay(nativePreviewRelay, input);
}
