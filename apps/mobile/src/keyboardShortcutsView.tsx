// Keep hardware commands inside the focused composer's native responder chain.
import { requireNativeView, requireOptionalNativeModule } from "expo";
import { useIsFocused } from "expo-router";
import type { ReactNode } from "react";

import { runComposerShortcut, type ComposerActions } from "./keyboardShortcuts.ts";

const NativeShortcuts = requireOptionalNativeModule("ComposerShortcuts")
  ? requireNativeView<{
      children: ReactNode;
      onShortcut: (event: { nativeEvent: { action: string } }) => void;
    }>("ComposerShortcuts")
  : undefined;

/** Older development clients still support TextInput's Escape fallback. */
export function ComposerShortcuts({
  children,
  actions,
}: {
  readonly children: ReactNode;
  readonly actions: ComposerActions;
}) {
  const focused = useIsFocused();
  if (!NativeShortcuts) return children;
  return (
    <NativeShortcuts
      onShortcut={({ nativeEvent }) => {
        if (focused) runComposerShortcut(nativeEvent.action, actions);
      }}
    >
      {children}
    </NativeShortcuts>
  );
}
