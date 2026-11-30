#!/usr/bin/env node
// Generates apps/web/src/generated/rust-licenses.json: the third-party Rust crates that ship in
// the desktop app/daemon (dependency graph of `kingscode-desktop`, host platform, no dev deps).
//
// Regenerate (offline; needs the crates in ~/.cargo/registry, i.e. a prior `cargo build`):
//   pnpm licenses:rust
// The output is checked in so the web build (which may run without cargo) never needs Rust.
// Re-run after changing Cargo.lock or the dependency set.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

import { buildRustLicenseManifest, collectRuntimeCrates } from "./lib/rust-licenses.mjs";

const ROOT_PACKAGE = "kingscode-desktop";
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outFile = path.join(repoRoot, "apps/web/src/generated/rust-licenses.json");

const hostTriple = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)?.[1];
if (!hostTriple) throw new Error("Could not determine the rustc host triple.");

const metadata = JSON.parse(
  execFileSync(
    "cargo",
    ["metadata", "--format-version", "1", "--locked", "--offline", "--filter-platform", hostTriple],
    { cwd: repoRoot, encoding: "utf8", maxBuffer: 256 * 1024 * 1024 },
  ),
);

const packages = collectRuntimeCrates(metadata, ROOT_PACKAGE);
const manifest = buildRustLicenseManifest(packages);

fs.mkdirSync(path.dirname(outFile), { recursive: true });
fs.writeFileSync(outFile, `${JSON.stringify(manifest)}\n`);

const withoutText = manifest.crates.filter((crate) => crate.texts.length === 0);
console.log(
  `Wrote ${path.relative(repoRoot, outFile)}: ${manifest.crates.length} crates, ` +
    `${Object.keys(manifest.texts).length} unique texts, ${withoutText.length} without a licence file.`,
);
