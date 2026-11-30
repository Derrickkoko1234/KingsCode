import { invoke } from "@tauri-apps/api/core";
import type { PickedThemeFile } from "@t3tools/contracts";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * Saves text through the native save dialog. Resolves to `null` outside Tauri so callers can
 * fall back to a browser download, `false` when the user cancelled, `true` once written.
 */
export async function saveTextFileNative(
  suggestedName: string,
  contents: string,
): Promise<boolean | null> {
  if (!isTauriRuntime()) return null;
  return invoke<boolean>("save_text_file", { suggestedName, contents });
}

export async function pickThemeFilesNative(): Promise<readonly PickedThemeFile[] | null> {
  const picked = await invoke<readonly PickedThemeFile[] | null>("pick_theme_files");
  return picked && picked.length > 0 ? picked : null;
}

/**
 * Absolute paths for files dragged in from the OS. WKWebView gives HTML5 drop handlers `File`
 * objects without paths, so the Rust side reads the drag pasteboard while the drag is over the
 * window and `getPathForFile` matches dropped files to those paths by name.
 */
export function createDroppedFilePathResolver() {
  let candidates: string[] = [];
  const resolved = new WeakMap<File, string>();
  const used = new Set<string>();
  let lastFetch = 0;

  const refresh = () => {
    lastFetch = Date.now();
    void invoke<string[]>("get_drag_pasteboard_paths")
      .then((paths) => {
        if (paths.length === 0) return;
        candidates = paths;
        used.clear();
      })
      .catch(() => undefined);
  };
  const hasFiles = (event: DragEvent) => event.dataTransfer?.types.includes("Files") === true;

  window.addEventListener(
    "dragenter",
    (event) => {
      if (!hasFiles(event)) return;
      // dragenter repeats for every element crossed; the pasteboard only changes per drag.
      if (event.relatedTarget === null || Date.now() - lastFetch > 2_000) refresh();
    },
    true,
  );
  const basename = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;

  return (file: File): string => {
    const known = resolved.get(file);
    if (known !== undefined) return known;
    const match = candidates.find((path) => !used.has(path) && basename(path) === file.name);
    if (match === undefined) return file.name;
    used.add(match);
    resolved.set(file, match);
    return match;
  };
}
