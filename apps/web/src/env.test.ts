import { afterEach, describe, expect, it, vi } from "vite-plus/test";

describe("isElectron", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.resetModules();
  });

  it("is false when neither desktopBridge nor Tauri internals are present", async () => {
    vi.stubGlobal("window", {});
    vi.resetModules();
    const { isElectron } = await import("./env");
    expect(isElectron).toBe(false);
  });

  it("is true when desktopBridge is installed", async () => {
    vi.stubGlobal("window", { desktopBridge: {} });
    vi.resetModules();
    const { isElectron } = await import("./env");
    expect(isElectron).toBe(true);
  });

  it("is true in Tauri before installTauriDesktopBridge installs desktopBridge", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.resetModules();
    const { isElectron } = await import("./env");
    expect(isElectron).toBe(true);
  });
});
