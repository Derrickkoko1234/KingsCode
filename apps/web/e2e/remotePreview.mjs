import assert from "node:assert/strict";
import { once } from "node:events";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const TIMEOUT = 20_000;
const HEADING = "Vite remote preview fixture";
const BEFORE = "Before hot update";
const AFTER = "After hot update";
const MODULE_PATH = "main.js";

const source = (value) => `
  document.querySelector("output").textContent = ${JSON.stringify(value)};
  if (import.meta.hot) import.meta.hot.accept();
`;

const shellQuote = (value) => `'${value.replaceAll("'", "'\\''")}'`;

async function waitForVitePort(readPtyScrollback) {
  const deadline = Date.now() + TIMEOUT;
  let scrollback;
  do {
    scrollback = await readPtyScrollback();
    const match = scrollback.match(/^KINGSCODE_VITE_PORT=(\d+)\s*$/m);
    if (match) return Number(match[1]);
    await delay(200);
  } while (Date.now() < deadline);
  throw new Error(`Vite did not start in the PTY:\n${scrollback}`);
}

async function pairDesktopClient(base, pairingCode) {
  const response = await fetch(new URL("/oauth/token", base), {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
      requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
      subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
      subject_token: pairingCode,
      scope: "preview:operate",
      client_label: "Preview tunnel E2E",
      client_device_type: "desktop",
    }),
  });
  assert.equal(response.status, 200, "preview-scoped desktop pairing");
  const { access_token: token } = await response.json();
  assert.ok(token, "pairing returned a bearer token");
  return token;
}

async function openDesktopTunnel(base, token, port) {
  const socket = new WebSocket(new URL("/ws", base));
  try {
    return await new Promise((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error("Timed out opening preview tunnel")),
        TIMEOUT,
      );
      socket.addEventListener("open", () => socket.send(JSON.stringify({ type: "auth", token })));
      socket.addEventListener("close", () => {
        clearTimeout(timer);
        reject(new Error("Desktop RPC socket closed before opening preview tunnel"));
      });
      socket.addEventListener("message", ({ data }) => {
        const frame = JSON.parse(data);
        if (frame.type === "auth_ok") {
          socket.send(
            JSON.stringify({
              type: "req",
              id: "preview",
              method: "preview.open_tunnel",
              params: { port },
            }),
          );
        } else if (frame.type === "auth_err" || (frame.type === "res" && frame.id === "preview")) {
          clearTimeout(timer);
          if (frame.ok) resolve(frame.result.tunnelPath);
          else reject(new Error(frame.error?.message ?? "Desktop preview authentication failed"));
        }
      });
    });
  } finally {
    socket.close();
  }
}

// Like the Tauri loopback proxy, give Chromium a separate origin and carry the original
// HTTP and HMR WebSocket bytes through the daemon's authenticated tunnel.
async function startLoopbackRelay(base, tunnelPath, token) {
  const sockets = new Set();
  const relay = net.createServer({ pauseOnConnect: true }, (connection) => {
    sockets.add(connection);
    const socket = new WebSocket(new URL(tunnelPath, base), {
      headers: { Authorization: `Bearer ${token}` },
    });
    socket.binaryType = "arraybuffer";
    connection.on("close", () => {
      sockets.delete(connection);
      socket.close();
    });
    connection.on("error", () => connection.destroy());
    connection.on("data", (chunk) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(chunk);
    });
    socket.addEventListener("open", () => connection.resume());
    socket.addEventListener("message", ({ data }) => connection.write(Buffer.from(data)));
    socket.addEventListener("close", () => connection.end());
    socket.addEventListener("error", () => connection.destroy());
  });
  relay.listen(0, "127.0.0.1");
  await once(relay, "listening");
  return {
    port: relay.address().port,
    close: () =>
      new Promise((resolve) => {
        relay.close(resolve);
        for (const socket of sockets) socket.destroy();
      }),
  };
}

export async function verifyRemotePreview({
  page,
  ready,
  projectDir,
  threadId,
  writePty,
  readPtyScrollback,
  rpc,
}) {
  const launcher = path.join(projectDir, "start-vite.mjs");
  fs.writeFileSync(
    path.join(projectDir, "index.html"),
    `<!doctype html>
    <title>${HEADING}</title>
    <h1>${HEADING}</h1>
    <output></output>
    <script type="module" src="/${MODULE_PATH}"></script>
  `,
  );
  fs.writeFileSync(path.join(projectDir, MODULE_PATH), source(BEFORE));
  fs.writeFileSync(
    launcher,
    `
    import { createServer } from ${JSON.stringify(import.meta.resolve("vite"))};
    const server = await createServer({
      configFile: false,
      root: ${JSON.stringify(projectDir)},
      server: { host: "127.0.0.1", port: 0, strictPort: true },
    });
    await server.listen();
    console.log("KINGSCODE_VITE_PORT=" + server.httpServer.address().port);
  `,
  );
  await writePty(`${shellQuote(process.execPath)} ${shellQuote(launcher)}`);
  const port = await waitForVitePort(readPtyScrollback);

  await page.goto(`${ready.httpUrl}/${ready.environmentId}/${threadId}`);
  const details = page.getByRole("button", { name: "Toggle thread details panel" });
  await details.waitFor({ timeout: TIMEOUT });
  if ((await details.getAttribute("aria-pressed")) !== "true") await details.click();
  const server = page.getByRole("region", { name: "Servers" }).getByRole("button", {
    name: new RegExp(`^localhost:${port} Terminal\\b`),
  });
  await server.click({ timeout: TIMEOUT });

  const context = page.context();
  const popupPromise = context.waitForEvent("page", { timeout: TIMEOUT });
  const openInBrowser = page.locator("[data-preview-view]").getByRole("button", {
    name: "Open in browser",
    exact: true,
  });
  const [popup] = await Promise.all([popupPromise, openInBrowser.click({ timeout: TIMEOUT })]);
  try {
    await popup.getByRole("heading", { name: HEADING }).waitFor({ timeout: TIMEOUT });
    const popupUrl = new URL(popup.url());
    assert.equal(popupUrl.origin, ready.httpUrl, "browser preview uses the daemon origin");
    assert.match(popupUrl.pathname, /^\/api\/preview-proxy\/[^/]+\/$/);
  } finally {
    await popup.close();
  }
  console.log(`[e2e:remote-preview] Verified PTY discovery and browser preview for port ${port}`);

  const token = await pairDesktopClient(ready.httpUrl, ready.pairingCode);
  const tunnelPath = await openDesktopTunnel(ready.httpUrl, token, port);
  const relay = await startLoopbackRelay(ready.httpUrl, tunnelPath, token);
  const preview = await context.newPage();
  try {
    const loopback = `http://127.0.0.1:${relay.port}`;
    const hmrSocketPromise = preview.waitForEvent("websocket", {
      predicate: (socket) => new URL(socket.url()).origin === loopback.replace(/^http/, "ws"),
      timeout: TIMEOUT,
    });
    const connected = hmrSocketPromise.then((socket) =>
      socket.waitForEvent("framereceived", {
        predicate: ({ payload }) => JSON.parse(payload).type === "connected",
        timeout: TIMEOUT,
      }),
    );
    const [hmrSocket, , response] = await Promise.all([
      hmrSocketPromise,
      connected,
      preview.goto(loopback, { timeout: TIMEOUT }),
    ]);
    assert.equal(response?.status(), 200);
    await preview.getByText(BEFORE, { exact: true }).waitFor({ timeout: TIMEOUT });
    await preview.evaluate(() => {
      document.body.dataset.previewDocument = "initial";
    });

    await Promise.all([
      hmrSocket.waitForEvent("framereceived", {
        predicate: ({ payload }) => JSON.parse(payload).type === "update",
        timeout: TIMEOUT,
      }),
      rpc("workspace.write_file", {
        cwd: projectDir,
        relativePath: MODULE_PATH,
        contents: source(AFTER),
      }),
    ]);
    await preview.getByText(AFTER, { exact: true }).waitFor({ timeout: TIMEOUT });
    assert.equal(await preview.locator("body").getAttribute("data-preview-document"), "initial");
    console.log("[e2e:remote-preview] Verified Vite HMR over the authenticated byte tunnel");
  } finally {
    await preview.close();
    await relay.close();
  }
}
