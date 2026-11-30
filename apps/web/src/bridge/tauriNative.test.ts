import { describe, expect, it } from "vitest";

import { createDroppedPathMatcher } from "./tauriNative";

describe("createDroppedPathMatcher", () => {
  it("matches dropped files to candidate paths by name", () => {
    const matcher = createDroppedPathMatcher();
    matcher.setCandidates(["/Users/me/docs/a.txt", "/Users/me/docs/b.png"]);
    const b = { name: "b.png" };
    expect(matcher.resolve(b)).toBe("/Users/me/docs/b.png");
    // Resolving the same File again is stable.
    expect(matcher.resolve(b)).toBe("/Users/me/docs/b.png");
    expect(matcher.resolve({ name: "a.txt" })).toBe("/Users/me/docs/a.txt");
  });

  it("gives same-named files from different folders different paths", () => {
    const matcher = createDroppedPathMatcher();
    matcher.setCandidates(["/one/readme.md", "/two/readme.md"]);
    const first = matcher.resolve({ name: "readme.md" });
    const second = matcher.resolve({ name: "readme.md" });
    expect([first, second].toSorted()).toEqual(["/one/readme.md", "/two/readme.md"]);
  });

  it("understands Windows separators", () => {
    const matcher = createDroppedPathMatcher();
    matcher.setCandidates(["C:\\Users\\me\\notes.txt"]);
    expect(matcher.resolve({ name: "notes.txt" })).toBe("C:\\Users\\me\\notes.txt");
  });

  it("falls back to the bare name without candidates and keeps the last drag's paths on an empty fetch", () => {
    const matcher = createDroppedPathMatcher();
    expect(matcher.resolve({ name: "x.txt" })).toBe("x.txt");
    matcher.setCandidates(["/p/x.txt"]);
    matcher.setCandidates([]);
    expect(matcher.resolve({ name: "x.txt" })).toBe("/p/x.txt");
  });

  it("starts over for a new drag", () => {
    const matcher = createDroppedPathMatcher();
    matcher.setCandidates(["/p/x.txt"]);
    expect(matcher.resolve({ name: "x.txt" })).toBe("/p/x.txt");
    matcher.setCandidates(["/q/x.txt"]);
    expect(matcher.resolve({ name: "x.txt" })).toBe("/q/x.txt");
  });
});
