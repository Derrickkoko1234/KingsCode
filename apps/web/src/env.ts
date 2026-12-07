// Electron preload installs `desktopBridge` and Tauri injects `__TAURI_INTERNALS__` before page
// scripts run. Checking both avoids a chunk-evaluation race in production builds where Rolldown
// hoists this module into a shared chunk imported by `bootstrap.ts` before `installTauriDesktopBridge`
// sets `window.desktopBridge`.
export const isElectron =
  typeof window !== "undefined" &&
  (window.desktopBridge !== undefined || "__TAURI_INTERNALS__" in window);
