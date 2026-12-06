import { describe, expect, it } from "vitest";

import {
  envMapsEqual,
  envMapToRows,
  isValidEnvVarKey,
  mergeParsedEnvRows,
  parseDotEnvBlock,
  serializeEnvRows,
} from "./projectEnvVars.logic";

describe("projectEnvVars.logic", () => {
  it("validates environment variable keys", () => {
    expect(isValidEnvVarKey("APP_ENV")).toBe(true);
    expect(isValidEnvVarKey("_PRIVATE_1")).toBe(true);
    expect(isValidEnvVarKey("")).toBe(false);
    expect(isValidEnvVarKey("123_BAD")).toBe(false);
    expect(isValidEnvVarKey("HAS SPACE")).toBe(false);
    expect(isValidEnvVarKey("A=B")).toBe(false);
  });

  it("parses .env blocks with comments, export prefixes, and quotes", () => {
    const parsed = parseDotEnvBlock(`
      # Comment line
      APP_ENV=staging
      export API_URL="https://example.com/v1?a=1&b=2"
      SINGLE='hello # not a comment'
      WITH_COMMENT=value # trailing comment
      EMPTY=
      MULTILINE="line1\\nline2"
      INVALID LINE
    `);
    expect(parsed).toEqual([
      { key: "APP_ENV", value: "staging" },
      { key: "API_URL", value: "https://example.com/v1?a=1&b=2" },
      { key: "SINGLE", value: "hello # not a comment" },
      { key: "WITH_COMMENT", value: "value" },
      { key: "EMPTY", value: "" },
      { key: "MULTILINE", value: "line1\nline2" },
    ]);
  });

  it("merges parsed entries into existing rows and overwrites matching keys", () => {
    let counter = 0;
    const merged = mergeParsedEnvRows(
      [
        { id: "r1", key: "APP_ENV", value: "dev" },
        { id: "r2", key: "", value: "" },
      ],
      [
        { key: "APP_ENV", value: "staging" },
        { key: "LOG_LEVEL", value: "debug" },
      ],
      () => `new-${++counter}`,
    );
    expect(merged).toEqual([
      { id: "r1", key: "APP_ENV", value: "staging" },
      { id: "new-1", key: "LOG_LEVEL", value: "debug" },
    ]);
  });

  it("serializes rows and catches invalid or duplicate keys", () => {
    expect(
      serializeEnvRows([
        { id: "1", key: "FOO", value: "bar" },
        { id: "2", key: "", value: "" },
      ]),
    ).toEqual({ ok: true, envVars: { FOO: "bar" } });

    expect(
      serializeEnvRows([
        { id: "1", key: "FOO", value: "a" },
        { id: "2", key: "FOO", value: "b" },
      ]),
    ).toEqual({ ok: false, error: 'Duplicate variable "FOO".' });

    expect(serializeEnvRows([{ id: "1", key: "", value: "orphan" }]).ok).toBe(false);
    expect(serializeEnvRows([{ id: "1", key: "BAD KEY", value: "x" }]).ok).toBe(false);
  });

  it("converts maps to sorted rows and compares maps accurately", () => {
    expect(envMapToRows({ Z_KEY: "1", A_KEY: "2" })).toEqual([
      { id: "env-0", key: "A_KEY", value: "2" },
      { id: "env-1", key: "Z_KEY", value: "1" },
    ]);
    expect(envMapsEqual({ A: "1", B: "2" }, { B: "2", A: "1" })).toBe(true);
    expect(envMapsEqual({ A: "1" }, { A: "2" })).toBe(false);
    expect(envMapsEqual({ A: "1" }, { A: "1", B: "" })).toBe(false);
  });
});
