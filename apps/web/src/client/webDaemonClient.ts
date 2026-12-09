/** Configures the shared daemon client for the web and desktop app. */
import {
  DaemonAuthError,
  KingsCodeDaemonClient,
  type DaemonBootstrapProvider,
} from "@kingscode/client/daemonClient";

import { acknowledgeRpcRequest, trackRpcRequestSent } from "../rpc/requestLatencyState";

/**
 * Mints a fresh single-use 30s WebSocket ticket for the RPC audience using the same-origin
 * HttpOnly browser session cookie (never cached or reused across connects/reconnects).
 */
export async function fetchBrowserWebSocketTicket(httpBaseUrl: string): Promise<string> {
  const url = `${httpBaseUrl.replace(/\/+$/, "")}/api/auth/websocket-ticket/rpc`;
  const response = await fetch(url, {
    method: "POST",
    credentials: "include",
  });
  if (response.status === 401) {
    throw new DaemonAuthError("WebSocket ticket request was rejected (HTTP 401)");
  }
  if (!response.ok) {
    throw new Error(`Failed to mint WebSocket ticket (HTTP ${response.status})`);
  }
  const raw = (await response.json()) as { readonly ticket?: unknown };
  if (typeof raw.ticket !== "string" || raw.ticket.trim().length === 0) {
    throw new Error("WebSocket ticket response was missing a ticket");
  }
  return raw.ticket;
}

/** Creates a client with web latency reporting and ticket auth for the default browser target. */
export function createWebDaemonClient(
  getBootstrap?: DaemonBootstrapProvider,
): KingsCodeDaemonClient {
  return new KingsCodeDaemonClient(getBootstrap, {
    latencyReporter: { acknowledgeRpcRequest, trackRpcRequestSent },
    getWebSocketTicket: fetchBrowserWebSocketTicket,
  });
}

let singletonClient: KingsCodeDaemonClient | null = null;

/** Returns the web app's default daemon client. */
export function getKingsCodeDaemonClient(): KingsCodeDaemonClient {
  if (!singletonClient) {
    singletonClient = createWebDaemonClient();
  }
  return singletonClient;
}
