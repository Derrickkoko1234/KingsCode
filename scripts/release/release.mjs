#!/usr/bin/env node
// Command-line steps of the release workflow (.github/workflows/release.yml). Each subcommand is
// one workflow step; the rules themselves live in lib.mjs.
//
//   plan --channel stable|beta [--version X.Y.Z]      decide version/tag/previous tag
//   set-version <version>                             write the version into every manifest
//   updater-config --out <file>                       Tauri config override for release builds
//   collect --label <target> --version <v> --out <dir> --fragments <dir> --base-url <url>
//   package-headless --binary <path> --web-dir <dir> --version <v> --label <target> --out <dir>
//   fragment --label <target> --file <tarball> --fragments <dir>
//   finalize --version <v> --fragments <dir> --notes-file <file> --out <dir>
//   is-newer --version <v> --feed <latest.json>       prints true when <v> is newer than the feed

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import {
  BUILD_TARGETS,
  HEADLESS_TARGETS,
  assetFileName,
  buildUpdaterManifest,
  compareVersions,
  formatChecksums,
  parseVersion,
  planFinalize,
  planHeadlessArchive,
  planRelease,
} from "./lib.mjs";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

function fail(message) {
  console.error(`error: ${message}`);
  process.exit(1);
}

function readJson(file) {
  return JSON.parse(fs.readFileSync(file, "utf8"));
}

function writeJson(file, value) {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

/** Appends `key=value` lines to $GITHUB_OUTPUT when running in Actions. */
function setOutputs(outputs) {
  for (const [key, value] of Object.entries(outputs)) console.log(`${key}=${value}`);
  const outputFile = process.env.GITHUB_OUTPUT;
  if (outputFile) {
    fs.appendFileSync(
      outputFile,
      Object.entries(outputs)
        .map(([key, value]) => `${key}=${value}\n`)
        .join(""),
    );
  }
}

function plan(args) {
  const { values } = parseArgs({
    args,
    options: { channel: { type: "string" }, version: { type: "string", default: "" } },
  });
  const tags = execFileSync("git", ["tag", "--list", "v*"], { cwd: repoRoot, encoding: "utf8" })
    .split("\n")
    .map((tag) => tag.trim())
    .filter(Boolean);
  const packageVersion = readJson(path.join(repoRoot, "package.json")).version;
  const result = planRelease({
    channel: values.channel ?? "",
    requestedVersion: values.version,
    tags,
    packageVersion,
  });
  setOutputs({
    version: result.version,
    tag: result.tag,
    previous_tag: result.previousTag ?? "",
    prerelease: String(values.channel === "beta"),
  });
}

/** Writes `version` into Cargo.toml (workspace), tauri.conf.json and the package.json files the
 * app reads its version from, so the binary, the updater and the web UI all agree. */
function setVersion(args) {
  const version = args[0] ?? "";
  if (parseVersion(version) === null) fail(`"${version}" is not a release version.`);

  const cargoPath = path.join(repoRoot, "Cargo.toml");
  const cargo = fs.readFileSync(cargoPath, "utf8");
  const workspaceVersion = /(\[workspace\.package\][^[]*?\nversion\s*=\s*")[^"]*(")/;
  if (!workspaceVersion.test(cargo)) fail("Cargo.toml has no [workspace.package] version.");
  fs.writeFileSync(cargoPath, cargo.replace(workspaceVersion, `$1${version}$2`));

  for (const relative of [
    "apps/desktop/src-tauri/tauri.conf.json",
    "package.json",
    "apps/web/package.json",
  ]) {
    // Replace only the top-level version string so the rest of the file keeps its formatting.
    const file = path.join(repoRoot, relative);
    const text = fs.readFileSync(file, "utf8");
    const topLevelVersion = /^(  "version":\s*")[^"]*(")/m;
    if (!topLevelVersion.test(text)) fail(`${relative} has no top-level "version".`);
    const updated = text.replace(topLevelVersion, `$1${version}$2`);
    if (JSON.parse(updated).version !== version) fail(`Could not set the version in ${relative}.`);
    fs.writeFileSync(file, updated);
  }
  console.log(`Set version ${version}`);
}

/** Config merged into tauri.conf.json for release builds. Without the updater keys the build
 * still succeeds, just without updater artifacts; without an Apple certificate macOS builds are
 * ad-hoc signed so they launch on Apple Silicon. */
function updaterConfig(args) {
  const { values } = parseArgs({ args, options: { out: { type: "string" } } });
  if (!values.out) fail("--out is required.");
  const pubkey = process.env.TAURI_UPDATER_PUBKEY?.trim() ?? "";
  const hasSigningKey = (process.env.TAURI_SIGNING_PRIVATE_KEY?.trim() ?? "") !== "";
  const stableFeed = process.env.KINGSCODE_UPDATE_ENDPOINT_STABLE?.trim() ?? "";
  const config = { bundle: {} };
  if (pubkey !== "" && hasSigningKey && stableFeed !== "") {
    config.bundle.createUpdaterArtifacts = true;
    config.plugins = { updater: { pubkey, endpoints: [stableFeed] } };
    console.log("Updater enabled: artifacts will be signed.");
  } else {
    console.log(
      "::warning::TAURI_UPDATER_PUBKEY / TAURI_SIGNING_PRIVATE_KEY not set; building without in-app updates.",
    );
  }
  if ((process.env.APPLE_CERTIFICATE?.trim() ?? "") === "") {
    config.bundle.macOS = { signingIdentity: "-" };
  }
  writeJson(values.out, config);
}

function sha256Of(file) {
  return createHash("sha256").update(fs.readFileSync(file)).digest("hex");
}

/** Copies one target's bundles to `out` under their published names and records the updater
 * entries and checksums in `fragments/<label>.json`. */
function collect(args) {
  const { values } = parseArgs({
    args,
    options: {
      label: { type: "string" },
      version: { type: "string" },
      out: { type: "string" },
      fragments: { type: "string" },
      "base-url": { type: "string" },
    },
  });
  const { label, version, out, fragments } = values;
  const baseUrl = values["base-url"];
  if (!label || !version || !out || !fragments || !baseUrl) {
    fail("--label, --version, --out, --fragments and --base-url are required.");
  }
  const target = BUILD_TARGETS[label];
  if (!target) fail(`Unknown build target "${label}".`);

  const bundleDir = [
    path.join(repoRoot, "target", target.rustTarget, "release", "bundle"),
    path.join(repoRoot, "apps/desktop/src-tauri/target", target.rustTarget, "release", "bundle"),
  ].find((candidate) => fs.existsSync(candidate));
  if (!bundleDir) fail(`No bundle directory found for ${target.rustTarget}.`);

  fs.mkdirSync(out, { recursive: true });
  fs.mkdirSync(fragments, { recursive: true });
  /** @type {Record<string, { name: string, signed: boolean }>} */
  const published = {};
  const checksums = [];
  for (const asset of target.assets) {
    const dir = path.join(bundleDir, asset.dir);
    const matches = fs.existsSync(dir)
      ? fs.readdirSync(dir).filter((file) => file.endsWith(asset.suffix))
      : [];
    if (matches.length !== 1) {
      fail(`Expected one *${asset.suffix} in ${dir}, found ${JSON.stringify(matches)}.`);
    }
    const source = path.join(dir, matches[0]);
    const name = assetFileName(version, label, asset.name);
    fs.copyFileSync(source, path.join(out, name));
    const signed = fs.existsSync(`${source}.sig`);
    if (signed) fs.copyFileSync(`${source}.sig`, path.join(out, `${name}.sig`));
    published[asset.name] = { name, signed };
    checksums.push({ name, sha256: sha256Of(source) });
    console.log(`${matches[0]} -> ${name}${signed ? " (+ .sig)" : ""}`);
  }

  /** @type {Record<string, { url: string, signature: string }>} */
  const platforms = {};
  for (const [key, assetName] of Object.entries(target.updater)) {
    const entry = published[assetName];
    if (!entry?.signed) continue;
    platforms[key] = {
      url: `${baseUrl}/${entry.name}`,
      signature: fs.readFileSync(path.join(out, `${entry.name}.sig`), "utf8").trim(),
    };
  }
  writeJson(path.join(fragments, `${label}.json`), { label, platforms, checksums });
}

const HEADLESS_README = `KingsCode headless daemon
=========================

This archive contains the \`kingscode\` command-line daemon, the web app it serves
(\`share/kingscode/web\`), and the KingsCode license.

Install it with the one-line installer:

  curl -fsSL https://kingscode.dev/install.sh | sh

Or unpack it anywhere and run the binary directly:

  ./bin/kingscode service install   # run the daemon in the background
  ./bin/kingscode pair              # pair this machine with the KingsCode app

\`./bin/kingscode serve --help\` lists the server options.
`;

/** Builds the headless release tarball: `bin/kingscode`, the built web app, LICENSE and a README. */
function packageHeadless(args) {
  const { values } = parseArgs({
    args,
    options: {
      binary: { type: "string" },
      "web-dir": { type: "string" },
      version: { type: "string" },
      label: { type: "string" },
      out: { type: "string" },
    },
  });
  const binary = values.binary;
  const webDir = values["web-dir"];
  const { version, label, out } = values;
  if (!binary || !webDir || !version || !label || !out) {
    fail("--binary, --web-dir, --version, --label and --out are required.");
  }
  const license = path.join(repoRoot, "LICENSE");
  let plan;
  try {
    plan = planHeadlessArchive({ version, label, hasLicense: fs.existsSync(license) });
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }
  if (!fs.existsSync(binary)) fail(`Binary not found: ${binary}`);
  if (!fs.existsSync(path.join(webDir, "index.html"))) {
    fail(`Web directory has no index.html: ${webDir}`);
  }

  const work = fs.mkdtempSync(path.join(os.tmpdir(), "kingscode-headless-"));
  try {
    const root = path.join(work, plan.root);
    fs.mkdirSync(path.join(root, "bin"), { recursive: true });
    fs.copyFileSync(binary, path.join(root, "bin", "kingscode"));
    fs.chmodSync(path.join(root, "bin", "kingscode"), 0o755);
    const webTarget = path.join(root, "share", "kingscode", "web");
    fs.mkdirSync(path.dirname(webTarget), { recursive: true });
    fs.cpSync(webDir, webTarget, { recursive: true });
    if (fs.existsSync(license)) fs.copyFileSync(license, path.join(root, "LICENSE"));
    fs.writeFileSync(path.join(root, "README.txt"), HEADLESS_README);
    fs.mkdirSync(out, { recursive: true });
    const tarball = path.resolve(out, plan.name);
    // System tar works with both GNU and BSD tar; keep its stdout off the result line.
    execFileSync("tar", ["-czf", tarball, "-C", work, plan.root], {
      stdio: ["ignore", "ignore", "inherit"],
    });
    console.log(tarball);
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

/** Records a headless tarball's checksum as a build fragment (`kind: "headless"`). */
function fragment(args) {
  const { values } = parseArgs({
    args,
    options: {
      label: { type: "string" },
      file: { type: "string" },
      fragments: { type: "string" },
    },
  });
  const { label, file, fragments } = values;
  if (!label || !file || !fragments) fail("--label, --file and --fragments are required.");
  if (!(label in HEADLESS_TARGETS)) {
    fail(
      `Unknown headless label "${label}"; expected one of ${Object.keys(HEADLESS_TARGETS).join(", ")}.`,
    );
  }
  if (!fs.existsSync(file)) fail(`File not found: ${file}`);
  fs.mkdirSync(fragments, { recursive: true });
  const checksum = { name: path.basename(file), sha256: sha256Of(file) };
  writeJson(path.join(fragments, `headless-${label}.json`), {
    label,
    kind: "headless",
    checksums: [checksum],
  });
  console.log(`${checksum.name} sha256=${checksum.sha256}`);
}

/** Merges the build fragments into `latest.json` (when any target was signed) and
 * `SHA256SUMS.txt`. */
function finalize(args) {
  const { values } = parseArgs({
    args,
    options: {
      version: { type: "string" },
      fragments: { type: "string" },
      "notes-file": { type: "string" },
      out: { type: "string" },
    },
  });
  const { version, fragments, out } = values;
  if (!version || !fragments || !out) fail("--version, --fragments and --out are required.");
  const fragmentFiles = fs
    .readdirSync(fragments, { recursive: true })
    .map(String)
    .filter((file) => file.endsWith(".json"));
  const parsed = fragmentFiles.map((file) => readJson(path.join(fragments, file)));
  let plan;
  try {
    plan = planFinalize({ fragments: parsed });
  } catch (error) {
    fail(error instanceof Error ? error.message : String(error));
  }

  fs.mkdirSync(out, { recursive: true });
  fs.writeFileSync(path.join(out, "SHA256SUMS.txt"), formatChecksums(plan.checksums));
  const notesFile = values["notes-file"];
  const notes =
    notesFile && fs.existsSync(notesFile) ? fs.readFileSync(notesFile, "utf8").trim() : "";
  const manifest = buildUpdaterManifest({
    version,
    notes,
    pubDate: new Date().toISOString(),
    fragments: plan.updaterFragments,
  });
  if (Object.keys(manifest.platforms).length === 0) {
    console.log("::warning::No signed updater artifacts; skipping latest.json.");
    return;
  }
  writeJson(path.join(out, "latest.json"), manifest);
  console.log(`latest.json covers ${Object.keys(manifest.platforms).join(", ")}`);
}

function isNewer(args) {
  const { values } = parseArgs({
    args,
    options: { version: { type: "string" }, feed: { type: "string" } },
  });
  const candidate = parseVersion(values.version ?? "");
  if (candidate === null) fail(`"${values.version}" is not a release version.`);
  let current = null;
  if (values.feed && fs.existsSync(values.feed)) {
    try {
      current = parseVersion(String(readJson(values.feed).version ?? ""));
    } catch {
      current = null;
    }
  }
  console.log(String(current === null || compareVersions(candidate, current) > 0));
}

const commands = {
  plan,
  "set-version": setVersion,
  "updater-config": updaterConfig,
  collect,
  "package-headless": packageHeadless,
  fragment,
  finalize,
  "is-newer": isNewer,
};
const [command, ...rest] = process.argv.slice(2);
const run = command ? commands[command] : undefined;
if (!run) fail(`Usage: release.mjs <${Object.keys(commands).join("|")}> [options]`);
try {
  run(rest);
} catch (error) {
  fail(error instanceof Error ? error.message : String(error));
}
