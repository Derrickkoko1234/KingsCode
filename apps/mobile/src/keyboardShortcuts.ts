/** Maps keys reported by the native TextInput without treating plain Return as Send. */
export function textInputShortcut(key: string): "dismiss" | undefined {
  return key === "Escape" ? "dismiss" : undefined;
}

/** Missing handlers represent commands unavailable in this composer or its current state. */
export interface ComposerActions {
  readonly send?: () => void;
  readonly queue?: () => void;
  readonly newThread?: () => void;
  readonly dismiss?: () => void;
}

/** Accept only known native commands. Queue must never fall back to immediate send. */
export function runComposerShortcut(action: string, actions: ComposerActions) {
  switch (action) {
    case "send":
    case "queue":
    case "newThread":
    case "dismiss":
      actions[action]?.();
  }
}
