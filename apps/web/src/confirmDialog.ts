import type { ConfirmDialogOptions, ConfirmDialogVariant } from "@t3tools/contracts";

export interface ConfirmDialogCheckboxOption {
  readonly label: string;
  readonly description?: string;
  readonly defaultChecked: boolean;
}

export interface ConfirmDialogCheckboxState {
  readonly label: string;
  readonly description?: string;
  readonly checked: boolean;
}

export interface ConfirmDialogWithCheckboxResult {
  readonly confirmed: boolean;
  readonly checked: boolean;
}

export type ConfirmDialogState =
  | { readonly status: "idle" }
  | {
      readonly status: "confirming";
      readonly message: string;
      readonly variant: ConfirmDialogVariant;
      readonly initialFocus: ConfirmDialogOptions["initialFocus"];
      readonly checkbox?: ConfirmDialogCheckboxState;
    }
  | {
      readonly status: "closing";
      readonly message: string;
      readonly variant: ConfirmDialogVariant;
      readonly initialFocus: ConfirmDialogOptions["initialFocus"];
      readonly checkbox?: ConfirmDialogCheckboxState;
    };

type PendingConfirmation = {
  readonly message: string;
  readonly variant: ConfirmDialogVariant;
  readonly initialFocus: ConfirmDialogOptions["initialFocus"];
  checkbox?: ConfirmDialogCheckboxState;
  readonly resolve: (confirmed: boolean, checked: boolean) => void;
};

const idleState: ConfirmDialogState = { status: "idle" };
let state: ConfirmDialogState = idleState;
let activeConfirmation: PendingConfirmation | null = null;
let queuedConfirmations: PendingConfirmation[] = [];
const listeners = new Set<() => void>();

function publish(next: ConfirmDialogState): void {
  state = next;
  for (const listener of listeners) {
    listener();
  }
}

function resolvePendingConfirmations(confirmed: boolean): void {
  activeConfirmation?.resolve(confirmed, activeConfirmation.checkbox?.checked ?? false);
  for (const confirmation of queuedConfirmations) {
    confirmation.resolve(confirmed, confirmation.checkbox?.checked ?? false);
  }
  activeConfirmation = null;
  queuedConfirmations = [];
}

export function readConfirmDialogState(): ConfirmDialogState {
  return state;
}

/**
 * Only themed hosts subscribe, so a subscriber is a mounted host. When the last
 * one leaves, pending confirmations resolve as cancelled.
 */
export function subscribeConfirmDialogHost(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    if (!listeners.delete(listener) || listeners.size > 0) return;
    resolvePendingConfirmations(false);
    publish(idleState);
  };
}

function enqueueConfirmation(
  message: string,
  options: ConfirmDialogOptions | undefined,
  checkbox: ConfirmDialogCheckboxState | undefined,
  resolve: (confirmed: boolean, checked: boolean) => void,
): void {
  const pending = {
    message,
    variant: options?.variant ?? "default",
    initialFocus: options?.initialFocus,
    ...(checkbox ? { checkbox } : {}),
    resolve,
  } satisfies PendingConfirmation;
  if (activeConfirmation || state.status === "closing") {
    queuedConfirmations.push(pending);
    return;
  }

  activeConfirmation = pending;
  publish({
    status: "confirming",
    message,
    variant: pending.variant,
    initialFocus: pending.initialFocus,
    ...(pending.checkbox ? { checkbox: pending.checkbox } : {}),
  });
}

/** Undefined means no themed host is available. */
export function requestConfirmDialog(
  message: string,
  options?: ConfirmDialogOptions,
): Promise<boolean> | undefined {
  if (listeners.size === 0) return undefined;

  return new Promise<boolean>((resolve) => {
    enqueueConfirmation(message, options, undefined, (confirmed) => resolve(confirmed));
  });
}

/** Requests a themed confirmation dialog with an optional checkbox. Returns `undefined` when no host is mounted. */
export function requestConfirmDialogWithCheckbox(
  message: string,
  options: ConfirmDialogOptions & { readonly checkbox: ConfirmDialogCheckboxOption },
): Promise<ConfirmDialogWithCheckboxResult> | undefined {
  if (listeners.size === 0) return undefined;

  return new Promise<ConfirmDialogWithCheckboxResult>((resolve) => {
    enqueueConfirmation(
      message,
      options,
      {
        label: options.checkbox.label,
        ...(options.checkbox.description ? { description: options.checkbox.description } : {}),
        checked: options.checkbox.defaultChecked,
      },
      (confirmed, checked) => resolve({ confirmed, checked }),
    );
  });
}

export function setConfirmDialogCheckbox(checked: boolean): void {
  if (state.status !== "confirming" || !activeConfirmation?.checkbox) return;

  const updatedCheckbox: ConfirmDialogCheckboxState = {
    ...activeConfirmation.checkbox,
    checked,
  };
  activeConfirmation.checkbox = updatedCheckbox;
  publish({
    ...state,
    checkbox: updatedCheckbox,
  });
}

export function isConfirmDialogActive(): boolean {
  return state.status !== "idle" || activeConfirmation !== null || queuedConfirmations.length > 0;
}

export function respondToConfirmDialog(confirmed: boolean): void {
  if (state.status !== "confirming" || !activeConfirmation) return;

  const confirmation = activeConfirmation;
  activeConfirmation = null;
  confirmation.resolve(confirmed, confirmation.checkbox?.checked ?? false);
  publish({
    status: "closing",
    message: state.message,
    variant: state.variant,
    initialFocus: state.initialFocus,
    ...(confirmation.checkbox ? { checkbox: confirmation.checkbox } : {}),
  });
}

export function completeConfirmDialogClose(): void {
  if (state.status !== "closing") return;

  const next = queuedConfirmations.shift();
  if (!next) {
    publish(idleState);
    return;
  }

  activeConfirmation = next;
  publish({
    status: "confirming",
    message: next.message,
    variant: next.variant,
    initialFocus: next.initialFocus,
    ...(next.checkbox ? { checkbox: next.checkbox } : {}),
  });
}

export function resetConfirmDialogForTests(): void {
  listeners.clear();
  resolvePendingConfirmations(false);
  publish(idleState);
}
