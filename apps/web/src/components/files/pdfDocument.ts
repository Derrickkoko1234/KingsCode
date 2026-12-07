import { getDocument, GlobalWorkerOptions, PDFWorker } from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import fallbackUrl from "pdfjs-dist/wasm/openjpeg_nowasm_fallback.js?url";

GlobalWorkerOptions.workerSrc = workerUrl;

const standardFonts = import.meta.glob<string>(
  "../../../node_modules/pdfjs-dist/standard_fonts/*",
  { query: "?url", import: "default", eager: true },
);
const cMaps = import.meta.glob<string>("../../../node_modules/pdfjs-dist/cmaps/*.bcmap", {
  query: "?url",
  import: "default",
  eager: true,
});
const wasm = import.meta.glob<string>("../../../node_modules/pdfjs-dist/wasm/*.{wasm,js}", {
  query: "?url",
  import: "default",
  eager: true,
});
export class BinaryDataFactory {
  async fetch({ kind, filename }: { kind: string; filename: string }) {
    const assets = kind === "cMapUrl" ? cMaps : kind === "wasmUrl" ? wasm : standardFonts;
    const directory = kind === "cMapUrl" ? "cmaps" : kind === "wasmUrl" ? "wasm" : "standard_fonts";
    const url = assets[`../../../node_modules/pdfjs-dist/${directory}/${filename}`];
    if (!url) throw new Error(`Unsupported PDF ${directory} asset.`);
    const response = await fetch(url);
    if (!response.ok || response.headers.get("content-type")?.startsWith("text/html"))
      throw new Error(`PDF ${directory} asset unavailable.`);
    return new Uint8Array(await response.arrayBuffer());
  }
}

// Without a shared worker, pdf.js starts a worker and recompiles its 1.3 MB script for every document.
// Tear it down after an idle grace period once every PDF preview has closed so the worker heap and
// WASM decoders do not stay resident for the rest of the session.
export const PDF_WORKER_IDLE_TTL_MS = 30_000;

interface SharedPdfWorker {
  readonly worker: PDFWorker;
  activeDocuments: number;
  idleTimer: ReturnType<typeof setTimeout> | undefined;
}

let sharedWorker: SharedPdfWorker | undefined;

function acquirePdfWorker(): SharedPdfWorker {
  const entry = (sharedWorker ??= {
    worker: new PDFWorker(),
    activeDocuments: 0,
    idleTimer: undefined,
  });
  if (entry.idleTimer !== undefined) {
    clearTimeout(entry.idleTimer);
    entry.idleTimer = undefined;
  }
  entry.activeDocuments += 1;
  return entry;
}

function releasePdfWorker(entry: SharedPdfWorker): void {
  entry.activeDocuments = Math.max(0, entry.activeDocuments - 1);
  if (entry.activeDocuments !== 0) return;
  entry.idleTimer = setTimeout(() => {
    entry.idleTimer = undefined;
    if (sharedWorker === entry) {
      sharedWorker = undefined;
    }
    void entry.worker.destroy();
  }, PDF_WORKER_IDLE_TTL_MS);
}

/**
 * Opens a PDF document on the shared pdf.js worker and releases the worker lease
 * once the returned loading task is destroyed.
 */
export function openPdf(bytes: ArrayBuffer) {
  const entry = acquirePdfWorker();
  let task: ReturnType<typeof getDocument>;
  try {
    task = getDocument({
      worker: entry.worker,
      data: new Uint8Array(bytes),
      useSystemFonts: true,
      useWorkerFetch: false,
      BinaryDataFactory,
      // PDF.js imports JavaScript decoders directly, bypassing BinaryDataFactory.
      wasmUrl: new URL(".", new URL(fallbackUrl, window.location.href)).href,
      canvasMaxAreaInBytes: 32 * 1024 * 1024,
      useWasm: true,
    });
  } catch (error) {
    releasePdfWorker(entry);
    throw error;
  }

  let released = false;
  const release = () => {
    if (released) return;
    released = true;
    releasePdfWorker(entry);
  };
  const originalDestroy = task.destroy.bind(task);
  task.destroy = () => {
    try {
      return originalDestroy().finally(release);
    } catch (error) {
      release();
      throw error;
    }
  };
  return task;
}
