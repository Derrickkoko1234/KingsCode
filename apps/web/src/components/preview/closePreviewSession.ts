import type { AtomCommandResult } from "@t3tools/client-runtime/state/runtime";
import type {
  EnvironmentId,
  PreviewCloseInput,
  PreviewSessionSnapshot,
  ScopedThreadRef,
} from "@t3tools/contracts";

import { rendersServerTabNatively } from "~/browser/previewRuntime";
import { originalPreviewUrl } from "~/client/kingsCodePreview";
import { useClosedViewStore } from "~/closedViewStore";
import { beginPreviewSessionClose, cancelPreviewSessionClose } from "~/previewStateStore";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { primaryEnvironmentIdAtom } from "~/state/primaryEnvironment";

interface ClosePreviewSessionInput<E> {
  readonly closePreview: (input: {
    readonly environmentId: EnvironmentId;
    readonly input: PreviewCloseInput;
  }) => Promise<AtomCommandResult<void, E>>;
  readonly snapshot: PreviewSessionSnapshot | null;
  readonly tabId: string;
  readonly threadRef: ScopedThreadRef;
}

export async function closePreviewSession<E>(
  input: ClosePreviewSessionInput<E>,
): Promise<AtomCommandResult<void, E>> {
  // Unmounting a webview destroys its page, so a tab this window renders stays mounted until the
  // server has unloaded it.
  const keepMounted = rendersServerTabNatively(
    input.threadRef.environmentId,
    appAtomRegistry.get(primaryEnvironmentIdAtom),
    input.snapshot,
  );
  if (!keepMounted) beginPreviewSessionClose(input.threadRef, input.tabId);
  const result = await input.closePreview({
    environmentId: input.threadRef.environmentId,
    input: { threadId: input.threadRef.threadId, tabId: input.tabId },
  });
  if (result._tag === "Failure") {
    cancelPreviewSessionClose(input.threadRef, input.snapshot, input.tabId);
    return result;
  }
  if (keepMounted) beginPreviewSessionClose(input.threadRef, input.tabId);
  if (input.snapshot) {
    const { snapshot } = input;
    const navStatus = snapshot.navStatus;
    const originalUrl =
      navStatus._tag === "Idle" ? undefined : originalPreviewUrl(snapshot, navStatus.url);
    useClosedViewStore.getState().remember({
      kind: "browser",
      threadRef: input.threadRef,
      // A reopened tab needs a fresh forward because closing this tab releases its listener.
      snapshot:
        navStatus._tag !== "Idle" && originalUrl !== undefined && originalUrl !== navStatus.url
          ? {
              ...snapshot,
              navStatus: { ...navStatus, url: originalUrl },
            }
          : snapshot,
    });
  }
  return result;
}
