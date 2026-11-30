// Pure helpers for scripts/generate-rust-licenses.mjs (no I/O except reading licence files).

import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";

const LICENSE_FILE_PATTERN = /^(licen[cs]e|copying|notice|unlicense|copyright)([-_.].*)?$/i;

/**
 * Walk the resolved dependency graph from `rootName` and return the third-party (registry/git)
 * packages whose code can end up in that binary: normal and build dependencies, never dev
 * dependencies, never workspace-internal (path) crates.
 *
 * @param {any} metadata parsed `cargo metadata --format-version 1` output
 * @param {string} rootName package name to start from
 */
export function collectRuntimeCrates(metadata, rootName) {
  const packagesById = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  const nodesById = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const root = metadata.packages.find((pkg) => pkg.name === rootName && pkg.source === null);
  if (!root) throw new Error(`Package "${rootName}" not found in cargo metadata.`);

  const seen = new Set([root.id]);
  const queue = [root.id];
  while (queue.length > 0) {
    const node = nodesById.get(queue.pop());
    if (!node) continue;
    for (const dep of node.deps ?? []) {
      // dep_kinds: [{ kind: null | "build" | "dev", target }]; keep an edge if any kind is not dev.
      const kinds = dep.dep_kinds ?? [{ kind: null }];
      if (!kinds.some((kind) => kind.kind !== "dev")) continue;
      if (seen.has(dep.pkg)) continue;
      seen.add(dep.pkg);
      queue.push(dep.pkg);
    }
  }

  return [...seen]
    .map((id) => packagesById.get(id))
    .filter((pkg) => pkg !== undefined && pkg.source !== null)
    .sort((a, b) => a.name.localeCompare(b.name) || a.version.localeCompare(b.version));
}

/** Read LICENSE, COPYING and NOTICE files beside a crate's manifest, sorted by file name. */
export function readLicenseTexts(manifestPath) {
  const dir = path.dirname(manifestPath);
  let names;
  try {
    names = fs.readdirSync(dir);
  } catch {
    return [];
  }
  const texts = [];
  for (const name of names.sort()) {
    if (!LICENSE_FILE_PATTERN.test(name)) continue;
    const file = path.join(dir, name);
    try {
      if (!fs.statSync(file).isFile()) continue;
      const text = fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n").trim();
      if (text.length > 0) texts.push(text);
    } catch {
      // Unreadable or binary file: skip.
    }
  }
  return texts;
}

function repositoryUrl(pkg) {
  const candidate = pkg.repository || pkg.homepage || null;
  if (!candidate) return null;
  try {
    const protocol = new URL(candidate).protocol;
    return protocol === "https:" || protocol === "http:" ? candidate : null;
  } catch {
    return null;
  }
}

/**
 * Build the compact manifest: `texts` maps a content hash to licence text so identical texts
 * (MIT/Apache boilerplate shared by many crates) are stored once.
 *
 * @param {ReadonlyArray<any>} packages cargo metadata package objects
 * @param {(manifestPath: string) => string[]} [readTexts]
 */
export function buildRustLicenseManifest(packages, readTexts = readLicenseTexts) {
  /** @type {Record<string, string>} */
  const texts = {};
  const crates = packages.map((pkg) => {
    const hashes = [];
    for (const text of readTexts(pkg.manifest_path)) {
      const hash = createHash("sha256").update(text).digest("hex").slice(0, 12);
      texts[hash] = text;
      if (!hashes.includes(hash)) hashes.push(hash);
    }
    return {
      name: pkg.name,
      version: pkg.version,
      license: pkg.license || (pkg.license_file ? "See license file" : "Unknown"),
      repository: repositoryUrl(pkg),
      texts: hashes,
    };
  });
  return { schemaVersion: 1, texts, crates };
}
