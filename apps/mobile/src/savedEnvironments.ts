// The metadata store contains only environment identities, labels and ordered origins.
import { readRouteOrigin } from "./routes.ts";

export interface SavedEnvironment {
  readonly id: string;
  readonly label: string;
  readonly routes: readonly string[];
}

function parseSavedEnvironment(value: unknown): SavedEnvironment {
  if (
    typeof value !== "object" ||
    value === null ||
    !("id" in value) ||
    typeof value.id !== "string" ||
    !value.id.trim() ||
    !("label" in value) ||
    typeof value.label !== "string" ||
    !value.label.trim() ||
    !("routes" in value) ||
    !Array.isArray(value.routes) ||
    value.routes.length === 0
  ) {
    throw new Error("Saved environment data is invalid.");
  }
  const routes = value.routes.map((route: unknown) => {
    const origin = typeof route === "string" ? readRouteOrigin(route) : null;
    if (!origin) throw new Error("A saved environment has an invalid route.");
    return origin;
  });
  return { id: value.id, label: value.label, routes: [...new Set(routes)] };
}

/** Decodes saved metadata and checks it before any route can be used. */
export function deserializeEnvironments(data: string | null): SavedEnvironment[] {
  if (data === null) return [];
  const entries: unknown = JSON.parse(data);
  if (!Array.isArray(entries)) throw new Error("Saved environment data is invalid.");
  const environments = entries.map(parseSavedEnvironment);
  if (new Set(environments.map(({ id }) => id)).size !== environments.length) {
    throw new Error("Saved environment data has duplicate identifiers.");
  }
  return environments;
}

/** Only writes the metadata fields, even when callers supply an object with a credential. */
export function serializeEnvironments(environments: readonly SavedEnvironment[]): string {
  return JSON.stringify(environments.map(parseSavedEnvironment));
}

/** Encodes a daemon identifier within SecureStore's restricted key alphabet. */
export function getCredentialKey(id: string): string {
  return `kingscode.environment.${encodeURIComponent(id).replace(/[.%]/g, (part) => (part === "%" ? "." : ".2E"))}`;
}
