import type { AuthPushTokenRegistrationRequest } from "@t3tools/contracts";

/** The saved alert choice, with null before the user has made a choice. */
export type PushAlertPreference = "enabled" | "disabled" | "skipped" | null;

/** The native token to register, or null to remove this platform's registration. */
export type PushRegistration = AuthPushTokenRegistrationRequest | null;

/** Offers alerts after the first saved pairing, once the pairing screen has closed. */
export function shouldOfferPushAlerts(
  firstPairingCompleted: boolean,
  pairingScreenOpen: boolean,
  preference: PushAlertPreference | undefined,
) {
  return firstPairingCompleted && !pairingScreenOpen && preference === null;
}

/** Android can report denied before its first prompt, even while the OS can still ask. */
export function needsPushSystemSettings(
  permission: { readonly denied: boolean; readonly canAskAgain: boolean },
  preference: PushAlertPreference | undefined,
  android: boolean,
) {
  const hasRequested = preference === "enabled" || preference === "disabled";
  return !permission.canAskAgain || (permission.denied && (!android || hasRequested));
}

/** Compares server state, where null means removed and undefined means unconfirmed. */
export function samePushRegistration(
  left: PushRegistration | undefined,
  right: PushRegistration | undefined,
) {
  if (left === right) return true;
  return Boolean(left && right && left.platform === right.platform && left.token === right.token);
}

/** Finds machines that still need a registration change for their current pairing. */
export function diffPushRegistrations<Machine extends object>(
  machines: readonly Machine[],
  desired: PushRegistration | undefined,
  confirmed: Pick<WeakMap<Machine, PushRegistration>, "get">,
) {
  if (desired === undefined) return [];
  return machines.filter((machine) => !samePushRegistration(confirmed.get(machine), desired));
}
