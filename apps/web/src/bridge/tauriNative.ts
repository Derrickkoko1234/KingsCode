import { invoke } from "@tauri-apps/api/core";
import { EditorId, type PickedThemeFile } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

const isKnownEditorId = Schema.is(EditorId);

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * Queries the desktop shell for editors installed on this machine, dropping any unknown IDs.
 * Resolves to an empty list outside Tauri or if the IPC call fails.
 */
export async function listAvailableEditorsNative(): Promise<readonly EditorId[]> {
  if (!isTauriRuntime()) return [];
  try {
    const raw = await invoke<readonly string[]>("list_available_editors");
    return Array.isArray(raw) ? raw.filter(isKnownEditorId) : [];
  } catch {
    return [];
  }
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

const basename = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;

/**
 * Matches dropped `File`s to candidate absolute paths by file name, each path once per drag, so
 * two dropped files that share a name resolve to two different paths. Handles POSIX and Windows
 * separators. A file with no candidate resolves to its bare name (the caller's "unknown" case).
 */
export function createDroppedPathMatcher() {
  let candidates: readonly string[] = [];
  const resolved = new WeakMap<object, string>();
  const used = new Set<string>();
  return {
    /** Replaces the candidates with the paths of a new drag. */
    setCandidates(paths: readonly string[]) {
      if (paths.length === 0) return;
      candidates = paths;
      used.clear();
    },
    resolve(file: { readonly name: string }): string {
      const known = resolved.get(file);
      if (known !== undefined) return known;
      const match = candidates.find((path) => !used.has(path) && basename(path) === file.name);
      if (match === undefined) return file.name;
      used.add(match);
      resolved.set(file, match);
      return match;
    },
  };
}

/**
 * Absolute paths for files dragged in from the OS. WKWebView gives HTML5 drop handlers `File`
 * objects without paths, so the Rust side reads the drag pasteboard while the drag is over the
 * window and `getPathForFile` matches dropped files to those paths by name.
 *
 * Platform support: macOS only. Windows and Linux have no equivalent "drag pasteboard" to read
 * between drag-enter and drop, and Tauri's native drag-drop handler (the only source of dropped
 * paths there) replaces the webview's own drop target, which disables HTML5 drag and drop
 * entirely. KingsCode needs HTML5 drops (composer mentions, theme drops, sidebar folder drops),
 * so the handler stays disabled and, off macOS, `getPathForFile` returns the bare file name.
 * See docs/desktop-updates.md ("Dropped-file paths on Windows and Linux").
 */
export function createDroppedFilePathResolver(
  options: { readonly fetchPaths?: () => Promise<readonly string[]> } = {},
) {
  const matcher = createDroppedPathMatcher();
  let lastFetch = 0;
  const fetchPaths = options.fetchPaths ?? (() => invoke<string[]>("get_drag_pasteboard_paths"));

  const refresh = () => {
    lastFetch = Date.now();
    void fetchPaths()
      .then((paths) => matcher.setCandidates(paths))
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

  return (file: File): string => matcher.resolve(file);
}
