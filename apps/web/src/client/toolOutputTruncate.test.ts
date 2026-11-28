import { describe, expect, it } from "vite-plus/test";

import { truncateToolOutput } from "./toolOutputTruncate";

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
});
