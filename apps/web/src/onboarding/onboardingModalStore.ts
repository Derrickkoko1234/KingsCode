/**
 * External store coordinating open/close state for the animated onboarding popup modal.
 */
import { useSyncExternalStore } from "react";

import type {
  OnboardingModalMode,
  OnboardingStep,
} from "../components/onboarding/onboardingModal.logic";

export interface OnboardingModalState {
  readonly open: boolean;
  readonly mode: OnboardingModalMode;
  readonly initialStep: OnboardingStep;
  readonly sessionId: number;
}

const INITIAL_STATE: OnboardingModalState = {
  open: false,
  mode: "first_run",
  initialStep: "welcome",
  sessionId: 0,
};

let modalState: OnboardingModalState = INITIAL_STATE;
const listeners = new Set<() => void>();

function emitChange(): void {
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): OnboardingModalState {
  return modalState;
}

/** Opens the floating onboarding popup modal (`first_run` by default, or `replay` from Settings). */
export function openOnboardingModal(options?: {
  readonly mode?: OnboardingModalMode;
  readonly initialStep?: OnboardingStep;
}): void {
  modalState = {
    open: true,
    mode: options?.mode ?? "first_run",
    initialStep: options?.initialStep ?? "welcome",
    sessionId: modalState.sessionId + 1,
  };
  emitChange();
}

/** Closes the onboarding popup modal while preserving the latest mode metadata. */
export function closeOnboardingModal(): void {
  if (!modalState.open) {
    return;
  }
  modalState = {
    ...modalState,
    open: false,
  };
  emitChange();
}

/** Subscribes to the global onboarding modal state. */
export function useOnboardingModalState(): OnboardingModalState {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** Resets modal store state between unit/browser tests. */
export function resetOnboardingModalStoreForTests(): void {
  modalState = INITIAL_STATE;
  emitChange();
}
