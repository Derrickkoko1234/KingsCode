import { describe, expect, it } from "vite-plus/test";

import {
  ambientPhaseOffsetSeconds,
  avatarPalette,
  BOT_AVATAR_STYLES,
  blobFrames,
  blobPath,
  dotLayout,
  faceFeatures,
  hashString,
  mixColor,
  prismFeatures,
  radarFeatures,
  resolveBotAvatar,
  seededRandom,
  shuffledAvatar,
  terminalFaceForMood,
  terminalFeatures,
} from "./botAvatar.logic";

describe("resolveBotAvatar", () => {
  it("keeps a bot's own avatar", () => {
    const avatar = { style: "face", color: "#123456", seed: 3 } as const;
    expect(resolveBotAvatar(avatar, "bot-1")).toBe(avatar);
  });

  it("gives a bot without one the same orb every time", () => {
    const first = resolveBotAvatar(null, "bot-1");
    expect(first.style).toBe("orb");
    expect(first.color).toMatch(/^#[0-9a-f]{6}$/);
    expect(resolveBotAvatar(null, "bot-1")).toEqual(first);
  });
});

describe("shuffledAvatar", () => {
  it("changes only the seed", () => {
    const avatar = { style: "blob", color: "#22c55e", seed: 5 } as const;
    const shuffled = shuffledAvatar(avatar, () => 0.5);
    expect(shuffled).toEqual({ ...avatar, seed: 5000 });
  });

  it("never lands on the same seed", () => {
    const avatar = { style: "blob", color: "#22c55e", seed: 0 } as const;
    expect(shuffledAvatar(avatar, () => 0).seed).toBe(1);
  });
});

describe("seeded details", () => {
  it("are stable for a seed", () => {
    expect(hashString("abc")).toBe(hashString("abc"));
    const a = seededRandom(42);
    const b = seededRandom(42);
    expect([a(), a(), a()]).toEqual([b(), b(), b()]);
    expect(faceFeatures(7)).toEqual(faceFeatures(7));
    expect(terminalFeatures(7)).toEqual(terminalFeatures(7));
    expect(radarFeatures(7)).toEqual(radarFeatures(7));
    expect(prismFeatures(7)).toEqual(prismFeatures(7));
  });

  it("stay in range", () => {
    const random = seededRandom(1);
    for (let index = 0; index < 100; index += 1) {
      const value = random();
      expect(value).toBeGreaterThanOrEqual(0);
      expect(value).toBeLessThan(1);
    }
    const offset = ambientPhaseOffsetSeconds(99);
    expect(offset).toBeLessThanOrEqual(0);
    expect(offset).toBeGreaterThanOrEqual(-6);
  });

  it("exposes KingsBot and the seven drawn styles", () => {
    expect(BOT_AVATAR_STYLES).toEqual([
      "kingsbot",
      "orb",
      "blob",
      "face",
      "dots",
      "terminal",
      "radar",
      "prism",
    ]);
  });
});

describe("terminalFaceForMood", () => {
  it("maps moods and reactions to crisp ASCII expressions", () => {
    expect(terminalFaceForMood("idle").glyph).toBe("•_•");
    expect(terminalFaceForMood("working").glyph).toBe(">_>");
    expect(terminalFaceForMood("celebrating").glyph).toBe("^_^");
    expect(terminalFaceForMood("paused").glyph).toBe("-_-");
    expect(terminalFaceForMood("failing").glyph).toBe("x_x");
    expect(terminalFaceForMood("idle", "eager").glyph).toBe("!_!");
    expect(terminalFaceForMood("paused", "eager").glyph).toBe("-_-");
    expect(terminalFaceForMood("idle", "sleepy").glyph).toBe("-_-");
    expect(terminalFaceForMood("idle", "worried").glyph).toBe("o_O");
  });
});

describe("radar and prism features", () => {
  it("places radar blips inside the scope", () => {
    const radar = radarFeatures(37);
    expect(radar.blips.length).toBeGreaterThanOrEqual(2);
    for (const blip of radar.blips) {
      const distance = Math.hypot(blip.x - 32, blip.y - 32);
      expect(distance).toBeLessThanOrEqual(20);
    }
  });

  it("picks valid prism geometry", () => {
    const prism = prismFeatures(71);
    expect([6, 8]).toContain(prism.sides);
  });
});

describe("colors", () => {
  it("mixes toward another color", () => {
    expect(mixColor("#000000", "#ffffff", 0.5)).toBe("#808080");
    expect(mixColor("#ff0000", "#000000", 0)).toBe("#ff0000");
  });

  it("falls back for a color it cannot read", () => {
    expect(avatarPalette("red").base).toBe("#6366f1");
  });
});

describe("blob outlines", () => {
  it("is one closed curve per point", () => {
    const path = blobPath([1, 1, 1, 1]);
    expect(path.startsWith("M32 10")).toBe(true);
    expect(path.endsWith("Z")).toBe(true);
    expect(path.match(/C/g)?.length).toBe(4);
  });

  it("gives frames that can morph into each other", () => {
    const frames = blobFrames(9);
    expect(frames).toHaveLength(3);
    const commands = frames.map((frame) => frame.replace(/[^MCZ]/g, ""));
    expect(new Set(commands).size).toBe(1);
  });

  it("needs at least three points", () => {
    expect(blobPath([1, 1])).toBe("");
  });
});

describe("dotLayout", () => {
  it("picks a layout by seed", () => {
    expect(dotLayout(0)).toHaveLength(3);
    expect(dotLayout(2)).toHaveLength(4);
    expect(dotLayout(3)).toHaveLength(7);
    expect(dotLayout(4)).toEqual(dotLayout(0));
  });
});
