import { describe, expect, it } from "vite-plus/test";

import { buildRustLicenseManifest, collectRuntimeCrates } from "./rust-licenses.mjs";

const REGISTRY = "registry+https://github.com/rust-lang/crates.io-index";

function pkg(name: string, source: string | null = REGISTRY, extra: object = {}) {
  return {
    id: `${name}@1.0.0`,
    name,
    version: "1.0.0",
    source,
    license: "MIT",
    license_file: null,
    repository: `https://example.com/${name}`,
    manifest_path: `/crates/${name}/Cargo.toml`,
    ...extra,
  };
}

function node(name: string, deps: Array<[string, Array<string | null>]> = []) {
  return {
    id: `${name}@1.0.0`,
    deps: deps.map(([dep, kinds]) => ({
      pkg: `${dep}@1.0.0`,
      dep_kinds: kinds.map((kind) => ({ kind, target: null })),
    })),
  };
}

describe("collectRuntimeCrates", () => {
  const metadata = {
    packages: [
      pkg("app", null),
      pkg("internal", null),
      pkg("serde"),
      pkg("cc"),
      pkg("insta"),
      pkg("itoa"),
      pkg("unrelated"),
    ],
    resolve: {
      nodes: [
        node("app", [
          ["internal", [null]],
          ["serde", [null]],
          ["cc", ["build"]],
          ["insta", ["dev"]],
        ]),
        node("internal", [["itoa", [null]]]),
        node("serde", [["itoa", [null, "dev"]]]),
        node("insta", [["unrelated", [null]]]),
        node("cc"),
        node("itoa"),
        node("unrelated"),
      ],
    },
  };

  it("keeps normal and build deps, drops dev deps and workspace crates", () => {
    const names = collectRuntimeCrates(metadata, "app").map((entry) => entry.name);
    expect(names).toEqual(["cc", "itoa", "serde"]);
  });

  it("keeps an edge that is both normal and dev, and walks through workspace crates", () => {
    const names = collectRuntimeCrates(metadata, "app").map((entry) => entry.name);
    expect(names).toContain("itoa");
  });

  it("throws when the root package is missing", () => {
    expect(() => collectRuntimeCrates(metadata, "nope")).toThrow(/not found/);
  });
});

describe("buildRustLicenseManifest", () => {
  it("dedupes identical license texts by hash and falls back to the SPDX expression", () => {
    const mit = "MIT License\n\nPermission is hereby granted";
    const texts: Record<string, string[]> = {
      "/crates/a/Cargo.toml": [mit, "Apache text"],
      "/crates/b/Cargo.toml": [mit],
      "/crates/c/Cargo.toml": [],
    };
    const manifest = buildRustLicenseManifest(
      [pkg("a"), pkg("b"), pkg("c", REGISTRY, { license: null, repository: "git://x" })],
      (manifestPath: string) => texts[manifestPath] ?? [],
    );

    expect(Object.keys(manifest.texts)).toHaveLength(2);
    const [a, b, c] = manifest.crates;
    expect(a!.texts).toHaveLength(2);
    expect(b!.texts).toEqual([a!.texts[0]]);
    expect(manifest.texts[b!.texts[0]!]).toBe(mit);
    expect(c).toMatchObject({ texts: [], license: "Unknown", repository: null });
  });
});
