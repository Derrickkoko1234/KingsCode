#!/usr/bin/env node
/**
 * End-to-end verification of Phase 3 headless packaging, installation, CLI lifecycle,
 * daemon-served browser mode (HttpOnly cookie pairing + WS ticket auth), live revocation,
 * HTTP security negative checks, and graceful SIGTERM teardown.
 */
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";

import { verifyRemotePreview } from "./remotePreview.mjs";
import {
  REPO_ROOT,
  WEB_DIST_DIR,
  chromium,
  resolveChromiumExecutable,
  runCommand,
  stopDaemon,
} from "./smoke.mjs";

// `scripts/release/lib.mjs` validates versions with `/^(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$/`,
// which rejects non-beta prerelease suffixes like `0.0.0-e2e`.
const PACKAGE_VERSION = "0.0.0-beta.0";
const PTY_MARKER = "KINGSCODE_BROWSER_PTY_OK";

/** Maps the current host OS/arch to the headless release label matching `scripts/install.sh`. */
function resolveHeadlessLabel() {
  if (process.platform === "darwin") {
    if (process.arch === "arm64") {
      return "macos-arm64";
    }
    if (process.arch === "x64") {
      // Mirror install.sh: report Apple Silicon when running under Rosetta translation.
      try {
        const translated = execFileSync("sysctl", ["-n", "sysctl.proc_translated"], {
          encoding: "utf8",
          stdio: ["ignore", "pipe", "ignore"],
        }).trim();
        if (translated === "1") {
          return "macos-arm64";
        }
      } catch {
        // Not translated or sysctl unavailable; keep x64.
      }
      return "macos-x64";
    }
  }
  if (process.platform === "linux") {
    if (process.arch === "x64") {
      return "linux-x64";
    }
    if (process.arch === "arm64") {
      return "linux-arm64";
    }
  }
  throw new Error(
    `Unsupported platform/arch for headless package: ${process.platform}/${process.arch}`,
  );
}

/** Runs a command and returns its UTF-8 stdout, inheriting stderr for diagnostics. */
function runCommandCapture(cmd, args, opts = {}) {
  console.log(`[e2e:browser-mode] $ ${cmd} ${args.join(" ")}`);
  return execFileSync(cmd, args, {
    cwd: REPO_ROOT,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
    ...opts,
  });
}

/** Spawns `<bin> serve --port 0 --data-dir <dataDir> --print-bootstrap-json` and parses its ready line. */
async function spawnInstalledDaemon(binPath, dataDir) {
  const args = ["serve", "--port", "0", "--data-dir", dataDir, "--print-bootstrap-json"];
  console.log(`[e2e:browser-mode] $ ${binPath} ${args.join(" ")}`);
  const child = spawn(binPath, args, {
    cwd: REPO_ROOT,
    env: { ...process.env },
    stdio: ["pipe", "pipe", "pipe"],
  });

  const stderrLines = [];
  const rlErr = readline.createInterface({ input: child.stderr });
  rlErr.on("line", (line) => {
    stderrLines.push(line);
    console.error(`[kingscode stderr] ${line}`);
  });

  const ready = await new Promise((resolve, reject) => {
    const rlOut = readline.createInterface({ input: child.stdout });
    const timer = setTimeout(() => {
      reject(
        new Error(
          `Timed out waiting for kingscode serve --print-bootstrap-json ready line. stderr:\n${stderrLines.join("\n")}`,
        ),
      );
    }, 20_000);

    rlOut.on("line", (line) => {
      const trimmed = line.trim();
      if (!trimmed) return;
      try {
        const parsed = JSON.parse(trimmed);
        clearTimeout(timer);
        resolve(parsed);
      } catch (err) {
        clearTimeout(timer);
        reject(new Error(`Invalid ready JSON line "${trimmed}": ${err}`));
      }
    });

    child.once("exit", (code, signal) => {
      clearTimeout(timer);
      reject(
        new Error(
          `kingscode serve exited early (code=${code}, signal=${signal}). stderr:\n${stderrLines.join("\n")}`,
        ),
      );
    });
  });

  return { child, ready };
}

/** Sends SIGTERM and verifies the daemon exits cleanly instead of requiring SIGKILL. */
async function stopDaemonWithSigterm(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) {
    return { code: child?.exitCode ?? null, signal: child?.signalCode ?? null };
  }
  return await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      try {
        child.kill("SIGKILL");
      } catch {
        // Ignore already dead process.
      }
      reject(new Error("Timed out waiting for kingscode serve to exit after SIGTERM"));
    }, 10_000);

    child.once("exit", (code, signal) => {
      clearTimeout(timer);
      resolve({ code, signal });
    });

    child.kill("SIGTERM");
  });
}

/** Sends a raw HTTP GET request over loopback without WHATWG URL dot-segment normalization. */
function rawHttpGet(port, rawPath) {
  return new Promise((resolve, reject) => {
    const req = http.request(
      {
        hostname: "127.0.0.1",
        port,
        path: rawPath,
        method: "GET",
      },
      (res) => {
        const chunks = [];
        res.on("data", (chunk) => chunks.push(chunk));
        res.on("end", () => {
          resolve({
            status: res.statusCode ?? 0,
            headers: res.headers,
            body: Buffer.concat(chunks).toString("utf8"),
          });
        });
      },
    );
    req.on("error", reject);
    req.setTimeout(10_000, () => {
      req.destroy(new Error(`HTTP GET ${rawPath} timed out`));
    });
    req.end();
  });
}

/**
 * Calls a daemon WS RPC from inside the authenticated browser page by minting a fresh single-use
 * ticket via `POST /api/auth/websocket-ticket/rpc` with the same-origin HttpOnly cookie.
 */
async function daemonWsRpcFromBrowserSession(page, httpUrl, method, params = {}) {
  return page.evaluate(
    async ({ httpUrl, method, params }) => {
      const base = httpUrl.replace(/\/+$/, "");
      const ticketRes = await fetch(`${base}/api/auth/websocket-ticket/rpc`, {
        method: "POST",
        credentials: "include",
      });
      if (!ticketRes.ok) {
        throw new Error(`POST /api/auth/websocket-ticket/rpc failed with HTTP ${ticketRes.status}`);
      }
      const ticketBody = await ticketRes.json();
      const ticket = ticketBody?.ticket;
      if (typeof ticket !== "string" || ticket.length === 0) {
        throw new Error(`Missing WS ticket in response: ${JSON.stringify(ticketBody)}`);
      }

      const wsUrl = `${base.replace(/^http/, "ws")}/ws`;
      return await new Promise((resolve, reject) => {
        const ws = new WebSocket(wsUrl);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error(`WS RPC timeout for ${method}`));
        }, 10_000);

        ws.addEventListener("open", () => {
          ws.send(JSON.stringify({ type: "auth", token: ticket }));
        });
        ws.addEventListener("error", () => {
          clearTimeout(timer);
          reject(new Error(`WS connection error calling ${method}`));
        });
        ws.addEventListener("message", (ev) => {
          if (typeof ev.data !== "string") return;
          const frame = JSON.parse(ev.data);
          if (frame.type === "auth_ok") {
            ws.send(JSON.stringify({ type: "req", id: "e2e-browser-rpc", method, params }));
          } else if (frame.type === "auth_err") {
            clearTimeout(timer);
            ws.close();
            reject(new Error(`WS auth error: ${frame.message}`));
          } else if (frame.type === "res" && frame.id === "e2e-browser-rpc") {
            clearTimeout(timer);
            ws.close();
            if (frame.ok) {
              resolve(frame.result);
            } else {
              reject(new Error(frame.error?.message ?? `RPC ${method} failed`));
            }
          }
        });
      });
    },
    { httpUrl, method, params },
  );
}

/**
 * Waits until the page has left `/pair` and rendered the authenticated app sidebar, retrying across
 * the post-pairing reload triggered by `PairingRouteSurface`.
 */
async function waitForAuthenticatedMainUi(page, timeoutMs = 30_000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const remaining = Math.max(1_000, deadline - Date.now());
    try {
      await page.waitForURL((url) => url.pathname !== "/pair", { timeout: remaining });
      await page
        .locator("[data-app-sidebar]")
        .first()
        .waitFor({ state: "visible", timeout: Math.max(1_000, deadline - Date.now()) });
      return;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      if (msg.includes("Execution context was destroyed") || msg.includes("navigation")) {
        await new Promise((resolve) => setTimeout(resolve, 150));
        continue;
      }
      throw err;
    }
  }
  throw new Error("Timed out waiting for authenticated main UI ([data-app-sidebar])");
}

async function main() {
  // 9. Skip the whole scenario on Windows.
  if (process.platform === "win32") {
    console.log("[e2e:browser-mode] Skipping headless install + browser-mode scenario on Windows.");
    return;
  }

  // 1. Build `kingscode` CLI binary and ensure `apps/web/dist/index.html` exists.
  const skipBuild = process.env.KINGSCODE_E2E_SKIP_BUILD === "1";
  if (!skipBuild) {
    runCommand("cargo", ["build", "-p", "kingscode-daemon", "--bin", "kingscode"]);
    if (!fs.existsSync(path.join(WEB_DIST_DIR, "index.html"))) {
      runCommand("pnpm", ["build:web"]);
    }
  }

  const builtKingscodeBin = path.join(REPO_ROOT, "target/debug/kingscode");
  if (!fs.existsSync(builtKingscodeBin)) {
    throw new Error(`Missing built kingscode binary at ${builtKingscodeBin}`);
  }
  if (!fs.existsSync(path.join(WEB_DIST_DIR, "index.html"))) {
    throw new Error(`Missing built web app at ${path.join(WEB_DIST_DIR, "index.html")}`);
  }

  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "kingscode-browser-e2e-"));
  const releaseOutDir = path.join(tempRoot, "release");
  const installDir = path.join(tempRoot, "install");
  const binDir = path.join(tempRoot, "bin");
  const dataDir = path.join(tempRoot, "daemon-data");
  const projectDir = path.join(tempRoot, "browser-project");
  fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
  fs.mkdirSync(projectDir, { recursive: true });

  let daemonProc = null;
  let browser = null;

  try {
    // 2. Package headless tarball, write SHA256SUMS.txt, and install via scripts/install.sh.
    const label = resolveHeadlessLabel();
    const pkgStdout = runCommandCapture("node", [
      path.join(REPO_ROOT, "scripts/release/release.mjs"),
      "package-headless",
      "--binary",
      builtKingscodeBin,
      "--web-dir",
      WEB_DIST_DIR,
      "--version",
      PACKAGE_VERSION,
      "--label",
      label,
      "--out",
      releaseOutDir,
    ]);
    const stdoutLines = pkgStdout
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);
    const tarballPath = stdoutLines.at(-1);
    const expectedTarballName = `kingscode-daemon-${PACKAGE_VERSION}-${label}.tar.gz`;
    if (!tarballPath || !fs.existsSync(tarballPath)) {
      throw new Error(`package-headless did not print an existing tarball path: ${pkgStdout}`);
    }
    if (path.basename(tarballPath) !== expectedTarballName) {
      throw new Error(
        `Expected tarball named ${expectedTarballName}, got ${path.basename(tarballPath)}`,
      );
    }

    const sha256 = createHash("sha256").update(fs.readFileSync(tarballPath)).digest("hex");
    fs.writeFileSync(
      path.join(releaseOutDir, "SHA256SUMS.txt"),
      `${sha256}  ${expectedTarballName}\n`,
      "utf8",
    );

    runCommand("sh", [path.join(REPO_ROOT, "scripts/install.sh")], {
      env: {
        ...process.env,
        KINGSCODE_DOWNLOAD_BASE: `file://${releaseOutDir}`,
        KINGSCODE_VERSION: PACKAGE_VERSION,
        KINGSCODE_INSTALL_DIR: installDir,
        KINGSCODE_BIN_DIR: binDir,
      },
    });

    const installedBin = path.join(binDir, "kingscode");
    const linkStat = fs.lstatSync(installedBin);
    if (!linkStat.isSymbolicLink()) {
      throw new Error(`Expected ${installedBin} to be a symlink`);
    }
    const linkTarget = fs.readlinkSync(installedBin);
    if (!linkTarget.endsWith(path.join("current", "bin", "kingscode"))) {
      throw new Error(
        `Expected ${installedBin} symlink to target .../current/bin/kingscode, got ${linkTarget}`,
      );
    }
    const resolvedBin = fs.realpathSync(installedBin);
    const resolvedInstallDir = fs.realpathSync(installDir);
    if (!resolvedBin.startsWith(`${resolvedInstallDir}${path.sep}`)) {
      throw new Error(
        `Expected installed binary ${resolvedBin} to resolve inside ${resolvedInstallDir}`,
      );
    }
    const bundledIndex = path.resolve(
      path.dirname(resolvedBin),
      "../share/kingscode/web/index.html",
    );
    if (!fs.existsSync(bundledIndex)) {
      throw new Error(`Expected bundled web index next to binary at ${bundledIndex}`);
    }
    console.log(
      `[e2e:browser-mode] Verified packaged tarball and symlink install at ${installedBin}`,
    );

    // 3. Start the installed binary with `--port 0`, `--data-dir`, `--print-bootstrap-json`, and NO `--web-dir`.
    const daemon = await spawnInstalledDaemon(installedBin, dataDir);
    daemonProc = daemon.child;
    const ready = daemon.ready;
    if (
      ready.ready !== true ||
      typeof ready.environmentId !== "string" ||
      ready.environmentId.length === 0 ||
      typeof ready.port !== "number" ||
      ready.port <= 0 ||
      typeof ready.httpUrl !== "string" ||
      !ready.httpUrl.startsWith("http://127.0.0.1:") ||
      typeof ready.pairingCode !== "string" ||
      ready.pairingCode.length === 0
    ) {
      throw new Error(`Unexpected --print-bootstrap-json payload: ${JSON.stringify(ready)}`);
    }

    const runtimeJsonPath = path.join(dataDir, "runtime.json");
    if (!fs.existsSync(runtimeJsonPath)) {
      throw new Error(`Expected runtime.json to exist at ${runtimeJsonPath}`);
    }
    console.log(
      `[e2e:browser-mode] Installed kingscode serve ready at ${ready.httpUrl} (environmentId=${ready.environmentId})`,
    );

    // 4. Verify `kingscode info` and `kingscode pair`.
    const infoOut = runCommandCapture(installedBin, ["info", "--data-dir", dataDir]);
    if (!infoOut.includes(ready.environmentId)) {
      throw new Error(
        `Expected kingscode info output to contain environmentId ${ready.environmentId}, got:\n${infoOut}`,
      );
    }

    const pairOut = runCommandCapture(installedBin, [
      "pair",
      "--data-dir",
      dataDir,
      "--label",
      "E2E",
      "--no-qr",
      "--url",
      `http://127.0.0.1:${ready.port}`,
    ]);
    const urlMatch = pairOut.match(/^URL:\s+(\S+)/m);
    if (!urlMatch) {
      throw new Error(`Could not find URL line in kingscode pair output:\n${pairOut}`);
    }
    const pairUrl = urlMatch[1];
    const expectedPairPrefix = `http://127.0.0.1:${ready.port}/pair#token=`;
    if (!pairUrl.startsWith(expectedPairPrefix) || pairUrl.length <= expectedPairPrefix.length) {
      throw new Error(`Expected pairing URL starting with ${expectedPairPrefix}, got ${pairUrl}`);
    }
    console.log("[e2e:browser-mode] Verified kingscode info and kingscode pair CLI commands");

    // 5. Playwright: pair via URL, verify CSP, token stripping, HttpOnly cookie, reload, and unauth guard.
    const executablePath = resolveChromiumExecutable();
    console.log(`[e2e:browser-mode] Launching Chromium from ${executablePath}`);
    browser = await chromium.launch({
      executablePath,
      headless: true,
    });

    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    const page = await context.newPage();

    const pageErrors = [];
    page.on("pageerror", (err) => {
      pageErrors.push(err);
      console.error(`[pageerror] ${err.stack ?? err.message}`);
    });
    page.on("console", (msg) => {
      if (msg.type() === "error") {
        console.error(`[console.error] ${msg.text()}`);
      }
    });

    const initialResponse = await page.goto(pairUrl, {
      waitUntil: "domcontentloaded",
      timeout: 30_000,
    });
    if (!initialResponse || initialResponse.status() !== 200) {
      throw new Error(
        `Expected HTTP 200 loading pairing URL, got ${initialResponse?.status() ?? "null"}`,
      );
    }
    const cspHeader = initialResponse.headers()["content-security-policy"] ?? "";
    if (!cspHeader.includes("frame-ancestors 'none'")) {
      throw new Error(
        `Expected Content-Security-Policy header with frame-ancestors 'none', got: "${cspHeader}"`,
      );
    }

    await waitForAuthenticatedMainUi(page, 30_000);

    if (page.url().includes("token=")) {
      throw new Error(`Expected pairing token to be stripped from URL, got ${page.url()}`);
    }

    const cookies = await context.cookies(ready.httpUrl);
    const sessionCookie = cookies.find((cookie) => cookie.name === "kingscode_session");
    if (!sessionCookie || !sessionCookie.value) {
      throw new Error(
        `Expected kingscode_session cookie to be set, got cookies: ${JSON.stringify(cookies.map((c) => c.name))}`,
      );
    }
    if (!sessionCookie.httpOnly) {
      throw new Error("Expected kingscode_session cookie to have HttpOnly=true");
    }
    const documentCookie = await page.evaluate(() => document.cookie);
    if (documentCookie.includes("kingscode_session=")) {
      throw new Error(
        "Expected HttpOnly kingscode_session cookie to be hidden from document.cookie",
      );
    }
    console.log(
      "[e2e:browser-mode] Verified CSP, token stripping, main UI, and HttpOnly session cookie",
    );

    // Reload: session cookie keeps the browser authenticated.
    await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
    await waitForAuthenticatedMainUi(page, 25_000);
    if (new URL(page.url()).pathname === "/pair") {
      throw new Error("Expected browser to remain authenticated after page reload");
    }
    console.log("[e2e:browser-mode] Verified cookie session persists across reload");

    // Second fresh context without a token must land on the pairing screen.
    const unauthContext = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    try {
      const unauthPage = await unauthContext.newPage();
      await unauthPage.goto(ready.httpUrl, { waitUntil: "domcontentloaded", timeout: 30_000 });
      await unauthPage
        .getByText("Pair with this environment")
        .first()
        .waitFor({ state: "visible", timeout: 20_000 });
      await unauthPage.locator("#pairing-token").waitFor({ state: "visible", timeout: 10_000 });
      if (new URL(unauthPage.url()).pathname !== "/pair") {
        throw new Error(`Expected unauthenticated context at /pair, got ${unauthPage.url()}`);
      }
      console.log("[e2e:browser-mode] Verified fresh unauthenticated browser shows pairing screen");
    } finally {
      await unauthContext.close().catch(() => undefined);
    }

    // 6. Over the browser session (cookie -> single-use WS ticket): project/thread RPCs + PTY round-trip.
    // (`kingscode serve` has no fake-agent seeding hook, so we exercise projects, threads, and a live PTY.)
    const initialProjects = await daemonWsRpcFromBrowserSession(
      page,
      ready.httpUrl,
      "project.list",
      {},
    );
    if (!Array.isArray(initialProjects?.projects)) {
      throw new Error(`Unexpected project.list result: ${JSON.stringify(initialProjects)}`);
    }

    const addedProject = await daemonWsRpcFromBrowserSession(page, ready.httpUrl, "project.add", {
      rootPath: projectDir,
      name: "BrowserE2EProject",
    });
    const projectId = addedProject?.project?.id;
    if (typeof projectId !== "string" || projectId.length === 0) {
      throw new Error(`project.add did not return a project id: ${JSON.stringify(addedProject)}`);
    }

    const listedProjects = await daemonWsRpcFromBrowserSession(
      page,
      ready.httpUrl,
      "project.list",
      {},
    );
    if (!listedProjects.projects?.some((project) => project.id === projectId)) {
      throw new Error(`Added project ${projectId} not found in project.list`);
    }

    const createdThread = await daemonWsRpcFromBrowserSession(
      page,
      ready.httpUrl,
      "thread.create",
      {
        projectId,
        title: "Browser mode E2E thread",
      },
    );
    const threadId = createdThread?.thread?.id;
    if (typeof threadId !== "string" || threadId.length === 0) {
      throw new Error(`thread.create did not return a thread id: ${JSON.stringify(createdThread)}`);
    }

    const listedThreads = await daemonWsRpcFromBrowserSession(page, ready.httpUrl, "thread.list", {
      projectId,
    });
    if (!listedThreads.threads?.some((thread) => thread.id === threadId)) {
      throw new Error(`Created thread ${threadId} not found in thread.list`);
    }
    console.log("[e2e:browser-mode] Verified project & thread WS RPCs via browser WS tickets");

    const terminalId = "e2e-browser-pty";
    const ptySnap = await daemonWsRpcFromBrowserSession(page, ready.httpUrl, "pty.open", {
      threadId,
      terminalId,
      cwd: projectDir,
      cols: 80,
      rows: 24,
    });
    const ptyId = ptySnap?.ptyId;
    if (typeof ptyId !== "string" || ptyId.length === 0) {
      throw new Error(`pty.open did not return a ptyId: ${JSON.stringify(ptySnap)}`);
    }
    const rpc = (method, params) =>
      daemonWsRpcFromBrowserSession(page, ready.httpUrl, method, params);
    const writePty = (command) =>
      rpc("pty.write", {
        ptyId,
        dataBase64: Buffer.from(`${command}\n`).toString("base64"),
      });

    const readPtyScrollback = async () => {
      const obs = await daemonWsRpcFromBrowserSession(page, ready.httpUrl, "pty.observe", {
        threadId,
        terminalId,
      });
      await daemonWsRpcFromBrowserSession(page, ready.httpUrl, "pty.detach", {
        ptyId: obs.snapshot.ptyId,
        subscriberId: obs.subscriberId,
        isAttached: false,
      });
      return Buffer.from(obs.snapshot.historyBase64, "base64").toString("utf8");
    };

    // Wait briefly for the interactive shell to print its first prompt before writing stdin.
    for (let attempt = 0; attempt < 40; attempt += 1) {
      if ((await readPtyScrollback()).trim().length > 0) break;
      await new Promise((resolve) => setTimeout(resolve, 250));
    }

    let sawPtyMarker = false;
    for (let writeAttempt = 0; writeAttempt < 3 && !sawPtyMarker; writeAttempt += 1) {
      await writePty(`echo ${PTY_MARKER}`);
      for (let poll = 0; poll < 30; poll += 1) {
        if ((await readPtyScrollback()).includes(PTY_MARKER)) {
          sawPtyMarker = true;
          break;
        }
        await new Promise((resolve) => setTimeout(resolve, 250));
      }
    }
    if (!sawPtyMarker) {
      throw new Error(`Expected ${PTY_MARKER} in live PTY scrollback over browser session`);
    }
    console.log("[e2e:browser-mode] Verified live PTY output over browser-session WS ticket");

    try {
      await verifyRemotePreview({
        page,
        ready,
        projectDir,
        threadId,
        writePty,
        readPtyScrollback,
        rpc,
      });
    } finally {
      await rpc("pty.close", { threadId, terminalId }).catch(() => undefined);
    }

    // 7. Revoke the E2E browser session via CLI and verify live sign-out in the open tab.
    let e2eClient = null;
    for (let attempt = 0; attempt < 20; attempt += 1) {
      const clientsJson = JSON.parse(
        runCommandCapture(installedBin, ["clients", "list", "--data-dir", dataDir, "--json"]),
      );
      const match = (clientsJson.clientSessions ?? []).find(
        (session) => session.client?.label === "E2E",
      );
      if (match?.connected) {
        e2eClient = match;
        break;
      }
      e2eClient = match ?? null;
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
    if (!e2eClient?.sessionId) {
      throw new Error("Expected kingscode clients list --json to include the E2E client session");
    }

    const clientsTable = runCommandCapture(installedBin, [
      "clients",
      "list",
      "--data-dir",
      dataDir,
    ]);
    if (!clientsTable.includes("E2E") || !clientsTable.includes(e2eClient.sessionId)) {
      throw new Error(
        `Expected kingscode clients list table to include E2E and ${e2eClient.sessionId}, got:\n${clientsTable}`,
      );
    }

    const revokeOut = runCommandCapture(installedBin, [
      "clients",
      "revoke",
      e2eClient.sessionId,
      "--data-dir",
      dataDir,
    ]);
    if (!revokeOut.includes(e2eClient.sessionId)) {
      throw new Error(`Unexpected kingscode clients revoke output:\n${revokeOut}`);
    }

    await page
      .getByText("This browser was signed out")
      .first()
      .waitFor({ state: "visible", timeout: 10_000 });
    await page.locator("#pairing-token").waitFor({ state: "visible", timeout: 5_000 });
    if (new URL(page.url()).pathname !== "/pair") {
      throw new Error(`Expected revoked page to navigate to /pair, got ${page.url()}`);
    }
    console.log("[e2e:browser-mode] Verified live revocation signs out the open browser page");

    // 8. Negative HTTP checks (unauthenticated).
    const healthRes = await rawHttpGet(ready.port, "/api/health");
    if (healthRes.status !== 401) {
      throw new Error(
        `Expected unauthenticated GET /api/health to return 401, got ${healthRes.status}: ${healthRes.body}`,
      );
    }

    const envRes = await rawHttpGet(ready.port, "/.well-known/t3/environment");
    if (envRes.status !== 200) {
      throw new Error(
        `Expected unauthenticated GET /.well-known/t3/environment to return 200, got ${envRes.status}`,
      );
    }
    const envJson = JSON.parse(envRes.body);
    if (envJson.environmentId !== ready.environmentId) {
      throw new Error(
        `Expected /.well-known/t3/environment environmentId=${ready.environmentId}, got ${envRes.body}`,
      );
    }

    for (const traversalPath of ["/assets/../../Cargo.toml", "/assets/%2e%2e/%2e%2e/Cargo.toml"]) {
      const traversalRes = await rawHttpGet(ready.port, traversalPath);
      if (traversalRes.status !== 404) {
        throw new Error(
          `Expected traversal ${traversalPath} to return 404, got ${traversalRes.status}`,
        );
      }
      if (
        traversalRes.body.includes("[workspace]") ||
        traversalRes.body.toLowerCase().includes("<!doctype html")
      ) {
        throw new Error(`Traversal ${traversalPath} returned unexpected body content`);
      }
    }
    console.log("[e2e:browser-mode] Verified negative HTTP security checks");

    // 9. Stop daemon with SIGTERM and assert `runtime.json` is removed.
    const exitInfo = await stopDaemonWithSigterm(daemonProc);
    daemonProc = null;
    if (exitInfo.code !== 0) {
      throw new Error(
        `Expected kingscode serve to exit with code 0 on SIGTERM, got code=${exitInfo.code}, signal=${exitInfo.signal}`,
      );
    }
    if (fs.existsSync(runtimeJsonPath)) {
      throw new Error(`Expected ${runtimeJsonPath} to be removed after SIGTERM`);
    }
    console.log("[e2e:browser-mode] Verified graceful SIGTERM shutdown removes runtime.json");

    if (pageErrors.length > 0) {
      throw new Error(
        `Uncaught pageerror(s) detected: ${pageErrors.map((e) => e.message).join("; ")}`,
      );
    }

    console.log("[e2e:browser-mode] ALL BROWSER-MODE E2E ASSERTIONS PASSED!");
  } catch (err) {
    if (browser) {
      const pages = browser.contexts().flatMap((c) => c.pages());
      if (pages[0]) {
        const bodyText = await pages[0]
          .locator("body")
          .innerText()
          .catch(() => "");
        if (bodyText) {
          console.error(
            `[e2e:browser-mode] DOM snapshot (first 1500 chars):\n${bodyText.slice(0, 1500)}`,
          );
        }
      }
    }
    throw err;
  } finally {
    if (browser) {
      await browser.close().catch(() => undefined);
    }
    await stopDaemon(daemonProc);
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
}

main().catch((err) => {
  console.error("[e2e:browser-mode] FAILED:", err);
  process.exit(1);
});
