/**
 * Pure helpers for parsing, validating, and serializing per-project environment
 * variables (including `.env` block paste/import).
 */

export interface ProjectEnvVarRow {
  readonly id: string;
  readonly key: string;
  readonly value: string;
}

const VALID_ENV_KEY_PATTERN = /^[A-Za-z_][A-Za-z0-9_.-]*$/;

/**
 * Checks whether an environment variable name is valid for POSIX/Windows shells.
 */
export function isValidEnvVarKey(key: string): boolean {
  const trimmed = key.trim();
  return trimmed.length > 0 && VALID_ENV_KEY_PATTERN.test(trimmed);
}

/**
 * Strips one layer of matching single or double quotes from a `.env` value,
 * handling common escape sequences in double-quoted values.
 */
function unquoteEnvValue(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    return trimmed
      .slice(1, -1)
      .replace(/\\n/g, "\n")
      .replace(/\\r/g, "\r")
      .replace(/\\t/g, "\t")
      .replace(/\\"/g, '"')
      .replace(/\\\\/g, "\\");
  }
  if (trimmed.length >= 2 && trimmed.startsWith("'") && trimmed.endsWith("'")) {
    return trimmed.slice(1, -1);
  }
  // Strip inline `# comment` only when preceded by whitespace on unquoted values.
  const commentIndex = trimmed.search(/\s+#/);
  return commentIndex >= 0 ? trimmed.slice(0, commentIndex).trimEnd() : trimmed;
}

/**
 * Parses a `.env`-formatted text block into key/value entries.
 * Ignores blank lines, `#` comments, and lines without `=`. Strips optional leading `export `.
 */
export function parseDotEnvBlock(text: string): ReadonlyArray<{
  readonly key: string;
  readonly value: string;
}> {
  const result: Array<{ readonly key: string; readonly value: string }> = [];
  const lines = text.split(/\r?\n/);
  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0 || trimmed.startsWith("#")) continue;
    const withoutExport = trimmed.startsWith("export ")
      ? trimmed.slice("export ".length).trimStart()
      : trimmed;
    const eqIndex = withoutExport.indexOf("=");
    if (eqIndex <= 0) continue;
    const key = withoutExport.slice(0, eqIndex).trim();
    if (!isValidEnvVarKey(key)) continue;
    const value = unquoteEnvValue(withoutExport.slice(eqIndex + 1));
    result.push({ key, value });
  }
  return result;
}

/**
 * Converts a daemon `Record<string, string>` map into sorted editable rows.
 */
export function envMapToRows(
  envVars: Readonly<Record<string, string>>,
  makeId: (index: number) => string = (index) => `env-${index}`,
): ReadonlyArray<ProjectEnvVarRow> {
  return Object.entries(envVars)
    .toSorted(([a], [b]) => a.localeCompare(b))
    .map(([key, value], index) => ({
      id: makeId(index),
      key,
      value,
    }));
}

/**
 * Merges parsed `.env` entries into existing rows, updating matching keys in place
 * and appending new keys.
 */
export function mergeParsedEnvRows(
  existing: ReadonlyArray<ProjectEnvVarRow>,
  parsed: ReadonlyArray<{ readonly key: string; readonly value: string }>,
  makeId: () => string,
): ReadonlyArray<ProjectEnvVarRow> {
  const next = existing.filter((row) => row.key.trim().length > 0 || row.value.length > 0);
  const indexByKey = new Map<string, number>();
  for (let i = 0; i < next.length; i += 1) {
    const k = next[i]!.key.trim();
    if (k.length > 0) indexByKey.set(k, i);
  }
  for (const entry of parsed) {
    const existingIndex = indexByKey.get(entry.key);
    if (existingIndex !== undefined) {
      next[existingIndex] = { ...next[existingIndex]!, key: entry.key, value: entry.value };
    } else {
      indexByKey.set(entry.key, next.length);
      next.push({ id: makeId(), key: entry.key, value: entry.value });
    }
  }
  return next;
}

/**
 * Validates and converts rows to the `Record<string, string>` payload for `project.update`.
 * Blank rows (both key and value empty) are ignored; rows with invalid or duplicate keys fail.
 */
export function serializeEnvRows(rows: ReadonlyArray<ProjectEnvVarRow>):
  | { readonly ok: true; readonly envVars: Record<string, string> }
  | {
      readonly ok: false;
      readonly error: string;
    } {
  const envVars: Record<string, string> = {};
  for (const row of rows) {
    const key = row.key.trim();
    if (key.length === 0 && row.value.length === 0) continue;
    if (!isValidEnvVarKey(key)) {
      return {
        ok: false,
        error:
          key.length === 0
            ? "Every variable with a value needs a key."
            : `Invalid variable name "${key}". Use letters, numbers, and underscores.`,
      };
    }
    if (Object.prototype.hasOwnProperty.call(envVars, key)) {
      return { ok: false, error: `Duplicate variable "${key}".` };
    }
    envVars[key] = row.value;
  }
  return { ok: true, envVars };
}

/**
 * Checks whether two `Record<string, string>` env maps have identical entries.
 */
export function envMapsEqual(
  a: Readonly<Record<string, string>>,
  b: Readonly<Record<string, string>>,
): boolean {
  const aKeys = Object.keys(a);
  const bKeys = Object.keys(b);
  if (aKeys.length !== bKeys.length) return false;
  for (const key of aKeys) {
    if (!Object.prototype.hasOwnProperty.call(b, key) || a[key] !== b[key]) {
      return false;
    }
  }
  return true;
}
