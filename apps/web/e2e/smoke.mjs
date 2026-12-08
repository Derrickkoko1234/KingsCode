#!/usr/bin/env node
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import readline from "node:readline";
import { fileURLToPath } from "node:url";

const require = createRequire(new URL("../package.json", import.meta.url));
export const { chromium } = require("playwright");

export const REPO_ROOT = path.resolve(import.meta.dirname, "../../..");
export const WEB_DIST_DIR = path.join(REPO_ROOT, "apps/web/dist");
// What each fake answers once its permission request is approved: fake-acp-agent, fake-claude-cli.
const APPROVED_REPLY = /^(Approved and executed\.|permission_allowed)$/;

const MIME_TYPES = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".json": "application/json; charset=utf-8",
  ".webmanifest": "application/manifest+json; charset=utf-8",
};

export function resolveChromiumExecutable() {
  try {
    const defaultPath = chromium.executablePath();
    if (defaultPath && fs.existsSync(defaultPath)) {
      return defaultPath;
    }
  } catch {
    // Fall through to cache lookup.
  }

  const cacheDir = path.join(os.homedir(), "Library/Caches/ms-playwright");
  if (fs.existsSync(cacheDir)) {
    const entries = fs
      .readdirSync(cacheDir)
      .filter((name) => name.startsWith("chromium-"))
      .sort()
      .reverse();
    for (const entry of entries) {
      const candidates = [
        path.join(
          cacheDir,
          entry,
          "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        ),
        path.join(
          cacheDir,
          entry,
          "chrome-mac/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        ),
      ];
      for (const candidate of candidates) {
        if (fs.existsSync(candidate)) {
          return candidate;
        }
      }
    }
  }

  throw new Error(
    "Could not locate Playwright Chromium binary. Check chromium.executablePath() or ~/Library/Caches/ms-playwright.",
  );
}

export function runCommand(cmd, args, opts = {}) {
  console.log(`[e2e] $ ${cmd} ${args.join(" ")}`);
  execFileSync(cmd, args, {
    cwd: REPO_ROOT,
    stdio: "inherit",
    ...opts,
  });
}

function startStaticServer(rootDir) {
  return new Promise((resolve, reject) => {
    const server = http.createServer((req, res) => {
      const reqUrl = new URL(req.url ?? "/", "http://127.0.0.1");
      let relPath = decodeURIComponent(reqUrl.pathname);
      if (relPath === "/") {
        relPath = "/index.html";
      }
      const joined = path.resolve(rootDir, `.${relPath}`);
      if (joined !== rootDir && !joined.startsWith(`${rootDir}${path.sep}`)) {
        res.writeHead(403);
        res.end("Forbidden");
        return;
      }

      let target = joined;
      if (!fs.existsSync(target) || fs.statSync(target).isDirectory()) {
        // SPA fallback for client routes.
        target = path.join(rootDir, "index.html");
      }

      const ext = path.extname(target).toLowerCase();
      const contentType = MIME_TYPES[ext] ?? "application/octet-stream";
      res.writeHead(200, { "Content-Type": contentType });
      fs.createReadStream(target).pipe(res);
    });

    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (!addr || typeof addr === "string") {
        reject(new Error("Failed to read static server address"));
        return;
      }
      resolve({
        server,
        port: addr.port,
        origin: `http://127.0.0.1:${addr.port}`,
      });
    });
  });
}

function createSeedRepo(baseDir) {
  const repoDir = path.join(baseDir, "smoke-repo");
  fs.mkdirSync(repoDir, { recursive: true });
  runCommand("git", ["init", "-b", "main"], { cwd: repoDir });
  runCommand("git", ["config", "user.name", "KingsCode E2E"], { cwd: repoDir });
  runCommand("git", ["config", "user.email", "e2e@kingscode.local"], { cwd: repoDir });
  fs.writeFileSync(path.join(repoDir, "README.md"), "# SmokeRepo\n", "utf8");
  fs.writeFileSync(path.join(repoDir, "hello.txt"), "initial line\n", "utf8");
  runCommand("git", ["add", "README.md", "hello.txt"], { cwd: repoDir });
  runCommand("git", ["commit", "-m", "Initial commit"], { cwd: repoDir });
  fs.writeFileSync(
    path.join(repoDir, "hello.txt"),
    "initial line\nKINGSCODE_DIFF_MARKER\n",
    "utf8",
  );
  return repoDir;
}

async function spawnTestDaemon(binPath, envVars) {
  const child = spawn(binPath, [], {
    cwd: REPO_ROOT,
    env: { ...process.env, ...envVars },
    stdio: ["pipe", "pipe", "pipe"],
  });

  const stderrLines = [];
  const rlErr = readline.createInterface({ input: child.stderr });
  rlErr.on("line", (line) => {
    stderrLines.push(line);
    console.error(`[daemon stderr] ${line}`);
  });

  const ready = await new Promise((resolve, reject) => {
    const rlOut = readline.createInterface({ input: child.stdout });
    const timer = setTimeout(() => {
      reject(
        new Error(
          `Timed out waiting for kingscode-daemon-test ready line. stderr:\n${stderrLines.join("\n")}`,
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
          `kingscode-daemon-test exited early (code=${code}, signal=${signal}). stderr:\n${stderrLines.join("\n")}`,
        ),
      );
    });
  });

  return { child, ready };
}

export async function stopDaemon(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) {
    return;
  }
  await new Promise((resolve) => {
    const forceTimer = setTimeout(() => {
      try {
        child.kill("SIGKILL");
      } catch {
        // Ignore already dead process.
      }
      resolve();
    }, 5_000);

    child.once("exit", () => {
      clearTimeout(forceTimer);
      resolve();
    });

    try {
      child.kill("SIGTERM");
    } catch {
      clearTimeout(forceTimer);
      resolve();
    }
  });
}

async function daemonWsRpcFromBrowser(page, ready, method, params = {}) {
  return page.evaluate(
    async ({ wsUrl, token, method, params }) => {
      return await new Promise((resolve, reject) => {
        const ws = new WebSocket(wsUrl);
        const timer = setTimeout(() => {
          ws.close();
          reject(new Error(`WS RPC timeout for ${method}`));
        }, 10_000);

        ws.addEventListener("open", () => {
          ws.send(JSON.stringify({ type: "auth", token }));
        });
        ws.addEventListener("error", () => {
          clearTimeout(timer);
          reject(new Error(`WS connection error calling ${method}`));
        });
        ws.addEventListener("message", (ev) => {
          if (typeof ev.data !== "string") return;
          const frame = JSON.parse(ev.data);
          if (frame.type === "auth_ok") {
            ws.send(JSON.stringify({ type: "req", id: "e2e-rpc", method, params }));
          } else if (frame.type === "auth_err") {
            clearTimeout(timer);
            ws.close();
            reject(new Error(`WS auth error: ${frame.message}`));
          } else if (frame.type === "res" && frame.id === "e2e-rpc") {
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
    { wsUrl: ready.wsUrl, token: ready.token, method, params },
  );
}

/** Reads the daemon's environment descriptor from the page, the way the app does. */
async function fetchEnvironmentDescriptor(page, ready) {
  const { status, descriptor } = await page.evaluate(
    async (url) => {
      const res = await fetch(url, { credentials: "omit" });
      return { status: res.status, descriptor: res.ok ? await res.json() : null };
    },
    `${ready.httpUrl.replace(/\/+$/, "")}/.well-known/t3/environment`,
  );
  if (descriptor === null) {
    throw new Error(`Environment descriptor request failed with HTTP ${status}`);
  }
  if (typeof descriptor.environmentId !== "string" || descriptor.environmentId.length === 0) {
    throw new Error(`Environment descriptor has no environmentId: ${JSON.stringify(descriptor)}`);
  }
  if (descriptor.environmentId === "kingscode-local") {
    throw new Error("Environment descriptor still reports the legacy kingscode-local id");
  }
  return descriptor;
}

/** Thread ids of the daemon's project, read over a fresh authenticated socket. */
async function listThreadIds(page, ready) {
  const res = await daemonWsRpcFromBrowser(page, ready, "thread.list", {
    projectId: ready.projectId,
  });
  return new Set((res.threads ?? []).map((thread) => thread.id));
}

async function main() {
  const skipBuild = process.env.KINGSCODE_E2E_SKIP_BUILD === "1";
  if (!skipBuild) {
    runCommand("cargo", [
      "build",
      "-p",
      "kingscode-test-fixtures",
      "--bin",
      "fake-acp-agent",
      "--bin",
      "fake-claude-cli",
    ]);
    runCommand("cargo", [
      "build",
      "-p",
      "kingscode-daemon",
      "--features",
      "test-bootstrap",
      "--bin",
      "kingscode-daemon-test",
    ]);
    if (!fs.existsSync(path.join(WEB_DIST_DIR, "index.html"))) {
      runCommand("pnpm", ["build:web"]);
    }
  }

  const fakeAgentBin = path.join(REPO_ROOT, "target/debug/fake-acp-agent");
  const fakeClaudeBin = path.join(REPO_ROOT, "target/debug/fake-claude-cli");
  const daemonBin = path.join(REPO_ROOT, "target/debug/kingscode-daemon-test");
  if (!fs.existsSync(fakeAgentBin) || !fs.existsSync(fakeClaudeBin) || !fs.existsSync(daemonBin)) {
    throw new Error(
      "Missing built fake-acp-agent, fake-claude-cli or kingscode-daemon-test binary",
    );
  }

  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "kingscode-e2e-"));
  const dataDir = path.join(tempRoot, "daemon-data");
  fs.mkdirSync(dataDir, { recursive: true, mode: 0o700 });
  const seedRepo = createSeedRepo(tempRoot);

  let staticSrv = null;
  let daemonProc = null;
  let daemonProcB = null;
  let browser = null;

  try {
    staticSrv = await startStaticServer(WEB_DIST_DIR);
    console.log(`[e2e] Static web server listening on ${staticSrv.origin}`);

    // KingsCode decides Claude is installed by finding `claude` on PATH, so put the fake there.
    const fakeBinDir = path.join(tempRoot, "bin");
    fs.mkdirSync(fakeBinDir);
    fs.symlinkSync(fakeClaudeBin, path.join(fakeBinDir, "claude"));

    const daemon = await spawnTestDaemon(daemonBin, {
      PATH: `${fakeBinDir}${path.delimiter}${process.env.PATH ?? ""}`,
      KINGSCODE_TEST_DATA_DIR: dataDir,
      KINGSCODE_TEST_ORIGINS: staticSrv.origin,
      KINGSCODE_FAKE_ACP_AGENT_BIN: fakeAgentBin,
      // The built-in Claude Code agent would otherwise run a real `claude` on the machine.
      KINGSCODE_FAKE_CLAUDE_CLI_BIN: fakeClaudeBin,
      KINGSCODE_TEST_SEED_PROJECT: seedRepo,
      // New threads default to Full access; this scenario exercises the approval card.
      KINGSCODE_TEST_UI_SETTINGS: JSON.stringify({ defaultRuntimeMode: "approval-required" }),
    });
    daemonProc = daemon.child;
    const ready = daemon.ready;
    console.log(`[e2e] Test daemon listening on ${ready.httpUrl} (projectId=${ready.projectId})`);

    const executablePath = resolveChromiumExecutable();
    console.log(`[e2e] Launching Chromium from ${executablePath}`);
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

    await page.addInitScript((bootstrapUrl) => {
      window.__KINGSCODE_TEST_BOOTSTRAP_URL__ = bootstrapUrl;
    }, ready.bootstrapUrl);

    // 1. App boots cleanly, connects to daemon, and renders SmokeRepo in the sidebar.
    await page.goto(staticSrv.origin, { waitUntil: "domcontentloaded", timeout: 30_000 });
    await page.getByText("SmokeRepo").first().waitFor({ timeout: 25_000 });
    console.log("[e2e] Connected to daemon and verified seeded SmokeRepo");

    // 2. Start a thread on SmokeRepo, send prompt triggering permission, approve it, and verify reply.
    const newThreadInRepo = page.getByRole("button", { name: "New thread in SmokeRepo" });
    if (await newThreadInRepo.count()) {
      await newThreadInRepo.first().click();
    } else {
      await page.getByRole("button", { name: "New thread" }).first().click();
    }

    const composer = page.locator('[data-testid="composer-editor"]').first();
    await composer.waitFor({ timeout: 15_000 });
    await composer.click();
    await page.keyboard.type("Please run trigger_permission now");

    const sendButton = page.getByRole("button", { name: "Send message" }).first();
    if (
      (await sendButton.isVisible().catch(() => false)) &&
      (await sendButton.isEnabled().catch(() => false))
    ) {
      await sendButton.click();
    } else {
      await page.keyboard.press("Enter");
    }

    const approveBtn = page.getByRole("button", { name: /^(Allow once|Approve)$/ }).first();
    await approveBtn.waitFor({ timeout: 20_000 });
    await approveBtn.click();
    console.log("[e2e] Approved pending permission request");

    await page.getByText(APPROVED_REPLY).first().waitFor({ timeout: 20_000 });
    console.log("[e2e] Observed the fake agent's reply after approval");

    // The local daemon is addressed by its persisted UUID, never the old `kingscode-local` id.
    const descriptorA = await fetchEnvironmentDescriptor(page, ready);
    const threadPath = new URL(page.url()).pathname;
    if (!threadPath.startsWith(`/${descriptorA.environmentId}/`)) {
      throw new Error(
        `Expected the thread route to start with /${descriptorA.environmentId}/, got ${threadPath}`,
      );
    }
    console.log(`[e2e] Thread route uses the daemon's environment id ${descriptorA.environmentId}`);

    // 3. Reload page and verify persisted prompt + reply reload from SQLite.
    await page.reload({ waitUntil: "domcontentloaded", timeout: 30_000 });
    await page.getByText("Please run trigger_permission now").first().waitFor({ timeout: 20_000 });
    await page.getByText(APPROVED_REPLY).first().waitFor({ timeout: 20_000 });
    console.log("[e2e] Verified persistence across page reload");

    // 4. Verify workspace search & git diff preview in the UI and daemon.
    const searchRes = await daemonWsRpcFromBrowser(page, ready, "workspace.search_contents", {
      cwd: seedRepo,
      query: "KINGSCODE_DIFF_MARKER",
      limit: 20,
      caseSensitive: true,
      wholeWord: false,
      useRegex: false,
    });
    if (!searchRes.matches?.some((m) => m.path === "hello.txt")) {
      throw new Error(
        `Expected workspace.search_contents match in hello.txt, got: ${JSON.stringify(searchRes)}`,
      );
    }

    const toggleRightPanel = page.locator('button[aria-label="Toggle right panel"]').first();
    await toggleRightPanel.waitFor({ timeout: 10_000 });
    await toggleRightPanel.click();
    const diffSurfaceBtn = page.getByRole("button", { name: /^Diff\b/ }).first();
    await diffSurfaceBtn.waitFor({ timeout: 10_000 });
    await diffSurfaceBtn.click();
    await page.getByText("hello.txt").first().waitFor({ timeout: 20_000 });
    console.log("[e2e] Verified workspace content search and UI Diff panel");

    // 5. Open Terminal drawer, send `echo KINGSCODE_E2E_OK`, and verify live PTY output.
    const toggleTerminal = page.locator('button[aria-label="Toggle terminal drawer"]').first();
    await toggleTerminal.waitFor({ timeout: 10_000 });
    await toggleTerminal.click();

    const canvas = page.locator("canvas").first();
    await canvas.waitFor({ timeout: 20_000 });

    // Wait until daemon reports the attached PTY session is running before typing.
    let activePty = null;
    for (let attempt = 0; attempt < 40; attempt += 1) {
      const list = await daemonWsRpcFromBrowser(page, ready, "pty.list", {});
      if (list.terminals?.length > 0 && list.terminals[0].status === "running") {
        activePty = list.terminals[0];
        break;
      }
      await new Promise((r) => setTimeout(r, 150));
    }
    if (!activePty) {
      throw new Error("Terminal drawer did not open a running PTY session");
    }

    // Reads the PTY scrollback through a short-lived observer.
    const readScrollback = async () => {
      const obs = await daemonWsRpcFromBrowser(page, ready, "pty.observe", {
        threadId: activePty.threadId,
        terminalId: activePty.terminalId,
      });
      await daemonWsRpcFromBrowser(page, ready, "pty.detach", {
        ptyId: obs.snapshot.ptyId,
        subscriberId: obs.subscriberId,
        isAttached: false,
      });
      return Buffer.from(obs.snapshot.historyBase64, "base64").toString("utf8");
    };

    // "running" only means the process exists: wait for the shell's first output (its prompt),
    // since a shell still starting up can drop keystrokes typed before it reads input.
    for (let attempt = 0; attempt < 60; attempt += 1) {
      if ((await readScrollback()).trim().length > 0) break;
      await new Promise((r) => setTimeout(r, 250));
    }

    const box = await canvas.boundingBox();
    if (!box) {
      throw new Error("Terminal canvas has no bounding box");
    }

    // Retype if a busy CI runner lost the first attempt (focus or keystrokes not landing).
    let sawMarker = false;
    for (let typingAttempt = 0; typingAttempt < 3 && !sawMarker; typingAttempt += 1) {
      await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
      await page.keyboard.type("echo KINGSCODE_E2E_OK", { delay: 15 });
      await page.keyboard.press("Enter");
      for (let attempt = 0; attempt < 40; attempt += 1) {
        if ((await readScrollback()).includes("KINGSCODE_E2E_OK")) {
          sawMarker = true;
          break;
        }
        await new Promise((r) => setTimeout(r, 250));
      }
      if (!sawMarker) {
        console.log(`[e2e] Terminal marker not seen after typing attempt ${typingAttempt + 1}`);
      }
    }
    if (!sawMarker) {
      throw new Error(
        "Expected KINGSCODE_E2E_OK in live PTY scrollback after typing into terminal drawer",
      );
    }
    console.log("[e2e] Verified live PTY terminal drawer binary WS round-trip");

    // 6. Folder browsing runs on the daemon host via `filesystem.browse`.
    const browseRes = await daemonWsRpcFromBrowser(page, ready, "filesystem.browse", {
      partialPath: tempRoot,
    });
    if (!browseRes.entries?.some((entry) => entry.name === path.basename(seedRepo))) {
      throw new Error(
        `Expected filesystem.browse to list ${path.basename(seedRepo)}, got: ${JSON.stringify(browseRes)}`,
      );
    }
    console.log("[e2e] Verified daemon-side filesystem.browse");

    // 7. A second daemon on its own data dir has its own identity and shares no threads.
    const dataDirB = path.join(tempRoot, "daemon-data-b");
    fs.mkdirSync(dataDirB, { recursive: true, mode: 0o700 });
    const seedRepoB = createSeedRepo(path.join(tempRoot, "b"));
    const daemonB = await spawnTestDaemon(daemonBin, {
      PATH: `${fakeBinDir}${path.delimiter}${process.env.PATH ?? ""}`,
      KINGSCODE_TEST_DATA_DIR: dataDirB,
      KINGSCODE_TEST_ORIGINS: staticSrv.origin,
      KINGSCODE_FAKE_ACP_AGENT_BIN: fakeAgentBin,
      KINGSCODE_FAKE_CLAUDE_CLI_BIN: fakeClaudeBin,
      KINGSCODE_TEST_SEED_PROJECT: seedRepoB,
    });
    daemonProcB = daemonB.child;
    const readyB = daemonB.ready;
    console.log(`[e2e] Second test daemon listening on ${readyB.httpUrl}`);

    const descriptorB = await fetchEnvironmentDescriptor(page, readyB);
    if (descriptorB.environmentId === descriptorA.environmentId) {
      throw new Error(`Both daemons report environment id ${descriptorA.environmentId}`);
    }

    const threadIdsABefore = await listThreadIds(page, ready);
    const [createdA, createdB] = await Promise.all([
      daemonWsRpcFromBrowser(page, ready, "thread.create", {
        projectId: ready.projectId,
        title: "Daemon A thread",
      }),
      daemonWsRpcFromBrowser(page, readyB, "thread.create", {
        projectId: readyB.projectId,
        title: "Daemon B thread",
      }),
    ]);
    const threadIdA = createdA.thread.id;
    const threadIdB = createdB.thread.id;
    const [threadIdsA, threadIdsB] = await Promise.all([
      listThreadIds(page, ready),
      listThreadIds(page, readyB),
    ]);
    if (!threadIdsA.has(threadIdA) || threadIdsA.has(threadIdB)) {
      throw new Error(`Daemon A thread list leaked or lost threads: ${[...threadIdsA].join(", ")}`);
    }
    if (!threadIdsB.has(threadIdB) || threadIdsB.has(threadIdA)) {
      throw new Error(`Daemon B thread list leaked or lost threads: ${[...threadIdsB].join(", ")}`);
    }
    for (const id of threadIdsABefore) {
      if (threadIdsB.has(id)) {
        throw new Error(`Daemon B lists daemon A's earlier thread ${id}`);
      }
    }
    console.log("[e2e] Verified two daemons keep separate identities and threads");

    if (pageErrors.length > 0) {
      throw new Error(
        `Uncaught pageerror(s) detected: ${pageErrors.map((e) => e.message).join("; ")}`,
      );
    }

    console.log("[e2e] ALL SMOKE ASSERTIONS PASSED!");
  } catch (err) {
    if (browser) {
      const pages = browser.contexts().flatMap((c) => c.pages());
      if (pages[0]) {
        const bodyText = await pages[0]
          .locator("body")
          .innerText()
          .catch(() => "");
        if (bodyText) {
          console.error(`[e2e] DOM snapshot (first 1500 chars):\n${bodyText.slice(0, 1500)}`);
        }
      }
    }
    throw err;
  } finally {
    if (browser) {
      await browser.close().catch(() => undefined);
    }
    await stopDaemon(daemonProc);
    await stopDaemon(daemonProcB);
    if (staticSrv?.server) {
      await new Promise((resolve) => staticSrv.server.close(() => resolve()));
    }
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
}

// Compare real paths so a symlinked checkout can't make the suite silently skip itself.
const isDirectExecution =
  typeof process.argv[1] === "string" &&
  fs.realpathSync(path.resolve(process.argv[1])) ===
    fs.realpathSync(fileURLToPath(import.meta.url));

if (isDirectExecution) {
  main().catch((err) => {
    console.error("[e2e] FAILED:", err);
    process.exit(1);
  });
}
