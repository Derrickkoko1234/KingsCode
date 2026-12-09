import { describe, expect, it } from "vite-plus/test";

import { truncateToolOutput } from "./toolOutputTruncate.ts";

describe("truncateToolOutput", () => {
  it("passes short outputs through unmodified", () => {
    const result = truncateToolOutput("line 1\nline 2", 200, 16 * 1024);
    expect(result.truncated).toBe(false);
    expect(result.text).toBe("line 1\nline 2");
    expect(result.totalLines).toBe(2);
  });

  it("truncates outputs exceeding line limit", () => {
    const manyLines = Array.from({ length: 250 }, (_, index) => `row-${index}`).join("\n");
    const result = truncateToolOutput(manyLines, 200, 1024 * 1024);
    expect(result.truncated).toBe(true);
    expect(result.totalLines).toBe(250);
    expect(result.text).toContain("row-199");
    expect(result.text).not.toContain("row-200\n");
    expect(result.text).toContain("[output truncated: 250 lines");
  });

  it("truncates single mega-line exceeding 16 KB UTF-8 byte cap", () => {
    const giantLine = "a".repeat(20 * 1024);
    const result = truncateToolOutput(giantLine, 200, 16 * 1024);
    expect(result.truncated).toBe(true);
    expect(result.totalLines).toBe(1);
    expect(result.totalBytes).toBe(20 * 1024);
    expect(result.text.length).toBeLessThan(17 * 1024);
    expect(result.text).toContain("16384 bytes");
  });

  it("matches splitting on line breaks for mixed line endings and multi-byte text", () => {
    const referenceTruncate = (input: string, maxLines: number, maxBytes: number) => {
      const encoder = new TextEncoder();
      const lines = input.split(/\r?\n/);
      let clipped = input;
      let truncated = false;
      if (lines.length > maxLines) {
        clipped = lines.slice(0, maxLines).join("\n");
        truncated = true;
      }
      const bytes = encoder.encode(clipped);
      if (bytes.byteLength > maxBytes) {
        clipped = new TextDecoder().decode(bytes.slice(0, maxBytes));
        truncated = true;
      }
      return { clipped, truncated, totalLines: lines.length };
    };
    const pieces = ["a", "é", "日本", "😀", "\n", "\r\n", "\r", " "];
    let seed = 7;
    const nextRandom = () => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed / 2147483648;
    };
    for (let round = 0; round < 400; round += 1) {
      const length = Math.floor(nextRandom() * 60);
      let input = "";
      for (let i = 0; i < length; i += 1) {
        input += pieces[Math.floor(nextRandom() * pieces.length)];
      }
      const maxLines = 1 + Math.floor(nextRandom() * 6);
      const maxBytes = 1 + Math.floor(nextRandom() * 40);
      const expected = referenceTruncate(input, maxLines, maxBytes);
      const actual = truncateToolOutput(input, maxLines, maxBytes);
      expect(actual.truncated).toBe(expected.truncated);
      expect(actual.totalLines).toBe(expected.totalLines);
      expect(actual.text.startsWith(expected.clipped)).toBe(true);
      if (!expected.truncated) {
        expect(actual.text).toBe(input);
      } else {
        expect(actual.text.slice(0, expected.clipped.length + 2)).toBe(`${expected.clipped}\n\n`);
      }
    }
  });
});
