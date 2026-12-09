/**
 * Client-side wrapper for the daemon's anonymous opt-in telemetry RPCs
 * (`telemetry.status`, `telemetry.set_consent`, `telemetry.track`).
 *
 * All external network batching happens inside the Rust daemon; this module only
 * queries consent state, toggles user preference, and forwards allowlisted UI
 * event markers over the authenticated loopback WebSocket.
 */
import type {
  TelemetryConsent,
  TelemetrySetConsentParams,
  TelemetrySetConsentResult,
  TelemetryStatusResult,
  TelemetryTrackParams,
  TelemetryTrackResult,
} from "@kingscode/protocol";
import { useCallback, useEffect, useSyncExternalStore } from "react";

import { isKingsCodeDaemonActive } from "@kingscode/client/daemonBootstrap";
import { getKingsCodeDaemonClient } from "./webDaemonClient";

export interface TelemetryClientState {
  readonly status: TelemetryStatusResult | null;
  readonly loading: boolean;
  readonly error: string | null;
}

export interface TelemetryRpcTransport {
  readonly isActive: () => boolean;
  readonly request: <TResult>(method: string, params?: unknown) => Promise<TResult>;
}

const defaultTransport: TelemetryRpcTransport = {
  isActive: isKingsCodeDaemonActive,
  request: <TResult>(method: string, params: unknown = {}) =>
    getKingsCodeDaemonClient().request<TResult>(method, params),
};

let transport: TelemetryRpcTransport = defaultTransport;
let snapshot: TelemetryClientState = {
  status: null,
  loading: false,
  error: null,
};
let inFlightFetch: Promise<TelemetryStatusResult | null> | null = null;
const listeners = new Set<() => void>();

function emitChange(): void {
  for (const listener of listeners) {
    listener();
  }
}

function setSnapshot(next: TelemetryClientState): void {
  snapshot = next;
  emitChange();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): TelemetryClientState {
  return snapshot;
}

/** Fetches the current telemetry status from the daemon and updates subscribers. */
export async function fetchTelemetryStatus(): Promise<TelemetryStatusResult | null> {
  if (!transport.isActive()) {
    setSnapshot({ status: null, loading: false, error: null });
    return null;
  }
  if (inFlightFetch !== null) {
    return inFlightFetch;
  }

  setSnapshot({
    status: snapshot.status,
    loading: true,
    error: null,
  });

  const promise = transport
    .request<TelemetryStatusResult>("telemetry.status", {})
    .then((status) => {
      setSnapshot({ status, loading: false, error: null });
      return status;
    })
    .catch((error: unknown) => {
      const message = error instanceof Error ? error.message : "Could not load telemetry settings.";
      setSnapshot({ status: snapshot.status, loading: false, error: message });
      return null;
    })
    .finally(() => {
      if (inFlightFetch === promise) {
        inFlightFetch = null;
      }
    });

  inFlightFetch = promise;
  return promise;
}

/** Persists an explicit user telemetry consent choice (`opted_in` or `opted_out`). */
export async function setTelemetryConsent(
  consent: Exclude<TelemetryConsent, "unset">,
): Promise<TelemetryStatusResult | null> {
  if (!transport.isActive()) {
    return null;
  }
  const params: TelemetrySetConsentParams = { consent };
  const result = await transport.request<TelemetrySetConsentResult>(
    "telemetry.set_consent",
    params,
  );
  setSnapshot({ status: result.status, loading: false, error: null });
  return result.status;
}

/**
 * Sends a fire-and-forget allowlisted UI telemetry event to the daemon.
 * Silently no-ops when the daemon is inactive or offline; the daemon itself
 * drops all events unless the user opted in and no kill-switch is set.
 */
export function trackTelemetryEvent(params: TelemetryTrackParams): void {
  if (!transport.isActive()) {
    return;
  }
  void transport.request<TelemetryTrackResult>("telemetry.track", params).catch(() => undefined);
}

/** Subscribes to live daemon telemetry consent & override status. */
export function useTelemetryStatus() {
  const state = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads initial daemon telemetry status once when mounted
  useEffect(() => {
    if (state.status === null && !state.loading && state.error === null && transport.isActive()) {
      void fetchTelemetryStatus();
    }
  }, [state.error, state.loading, state.status]);

  const refresh = useCallback(() => fetchTelemetryStatus(), []);
  const updateConsent = useCallback(
    (consent: Exclude<TelemetryConsent, "unset">) => setTelemetryConsent(consent),
    [],
  );

  return {
    status: state.status,
    loading: state.loading,
    error: state.error,
    refresh,
    setConsent: updateConsent,
  };
}

/** Overrides the daemon transport in unit/browser tests. */
export function setTelemetryTransportForTests(nextTransport: TelemetryRpcTransport): void {
  transport = nextTransport;
  inFlightFetch = null;
  setSnapshot({ status: null, loading: false, error: null });
}

/** Restores the default daemon transport and clears cached telemetry state. */
export function resetTelemetryClientForTests(): void {
  transport = defaultTransport;
  inFlightFetch = null;
  setSnapshot({ status: null, loading: false, error: null });
}
