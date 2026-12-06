import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const workerInstances: Array<{ readonly destroy: ReturnType<typeof vi.fn> }> = [];
const getDocumentMock = vi.fn();

vi.mock("pdfjs-dist", () => {
  class MockPDFWorker {
    readonly destroy = vi.fn(() => Promise.resolve());
    constructor() {
      workerInstances.push(this);
    }
  }
  return {
    GlobalWorkerOptions: { workerSrc: "" },
    PDFWorker: MockPDFWorker,
    getDocument: (...args: unknown[]) => getDocumentMock(...args),
  };
});

vi.mock("pdfjs-dist/build/pdf.worker.min.mjs?url", () => ({
  default: "http://localhost/pdf.worker.min.mjs",
}));

vi.mock("pdfjs-dist/wasm/openjpeg_nowasm_fallback.js?url", () => ({
  default: "http://localhost/assets/pdfjs/openjpeg_nowasm_fallback.js",
}));

import { openPdf, PDF_WORKER_IDLE_TTL_MS } from "./pdfDocument";

describe("pdfDocument shared worker lifecycle", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    workerInstances.length = 0;
    getDocumentMock.mockReset();
    vi.stubGlobal("window", { location: { href: "http://localhost/" } });
    getDocumentMock.mockImplementation(() => ({
      promise: Promise.resolve({}),
      destroy: vi.fn(() => Promise.resolve()),
    }));
  });

  afterEach(async () => {
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS);
    await Promise.resolve();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("shares one worker across concurrent documents and destroys it after the idle TTL", async () => {
    const first = openPdf(new ArrayBuffer(8));
    const second = openPdf(new ArrayBuffer(8));

    expect(workerInstances).toHaveLength(1);
    const worker = workerInstances[0]!;

    // Destroying the first document while the second is still open keeps the worker alive.
    await first.destroy();
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS * 2);
    expect(worker.destroy).not.toHaveBeenCalled();

    // Repeated destroy calls on the same task must not corrupt the active document refcount.
    await first.destroy();
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS * 2);
    expect(worker.destroy).not.toHaveBeenCalled();

    // Once the last document closes, the worker stays warm until the idle grace period elapses.
    await second.destroy();
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS - 1);
    expect(worker.destroy).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1);
    expect(worker.destroy).toHaveBeenCalledTimes(1);

    // Opening another PDF after teardown allocates a fresh worker.
    const third = openPdf(new ArrayBuffer(8));
    expect(workerInstances).toHaveLength(2);
    await third.destroy();
  });

  it("cancels idle teardown when another PDF opens before the grace period ends", async () => {
    const first = openPdf(new ArrayBuffer(8));
    const worker = workerInstances[0]!;

    await first.destroy();
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS - 1_000);
    expect(worker.destroy).not.toHaveBeenCalled();

    const reopened = openPdf(new ArrayBuffer(8));
    expect(workerInstances).toHaveLength(1);

    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS * 2);
    expect(worker.destroy).not.toHaveBeenCalled();

    await reopened.destroy();
    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS);
    expect(worker.destroy).toHaveBeenCalledTimes(1);
  });

  it("releases the worker lease if getDocument throws synchronously", () => {
    getDocumentMock.mockImplementationOnce(() => {
      throw new Error("boom");
    });

    expect(() => openPdf(new ArrayBuffer(8))).toThrow("boom");
    expect(workerInstances).toHaveLength(1);

    vi.advanceTimersByTime(PDF_WORKER_IDLE_TTL_MS);
    expect(workerInstances[0]!.destroy).toHaveBeenCalledTimes(1);
  });
});
