// Node 22 (what local development and CI run) ships `Symbol.dispose` but not `DisposableStack` or
// `SuppressedError`, which landed in Node 24. Unit tests use `DisposableStack` to scope global and
// spy cleanup, so install a spec-shaped fallback when the runtime lacks one. Browser tests run in
// Chromium, which already has both.

type Disposer = () => void;

class SuppressedErrorFallback extends Error {
  error: unknown;
  suppressed: unknown;

  constructor(error: unknown, suppressed: unknown, message?: string) {
    super(message);
    this.name = "SuppressedError";
    this.error = error;
    this.suppressed = suppressed;
  }
}

class DisposableStackFallback {
  #disposers: Disposer[] = [];
  #disposed = false;

  get disposed(): boolean {
    return this.#disposed;
  }

  #assertActive(): void {
    if (this.#disposed) throw new ReferenceError("DisposableStack is already disposed");
  }

  use<T extends Disposable | null | undefined>(value: T): T {
    this.#assertActive();
    if (value === null || value === undefined) return value;
    const dispose = value[Symbol.dispose];
    if (typeof dispose !== "function") throw new TypeError("Value is not disposable");
    this.#disposers.push(() => dispose.call(value));
    return value;
  }

  adopt<T>(value: T, onDispose: (value: T) => void): T {
    this.#assertActive();
    if (typeof onDispose !== "function") throw new TypeError("onDispose must be a function");
    this.#disposers.push(() => onDispose(value));
    return value;
  }

  defer(onDispose: Disposer): void {
    this.#assertActive();
    if (typeof onDispose !== "function") throw new TypeError("onDispose must be a function");
    this.#disposers.push(onDispose);
  }

  move(): DisposableStackFallback {
    this.#assertActive();
    const moved = new DisposableStackFallback();
    moved.#disposers = this.#disposers;
    this.#disposers = [];
    this.#disposed = true;
    return moved;
  }

  dispose(): void {
    if (this.#disposed) return;
    this.#disposed = true;
    let failed = false;
    let failure: unknown;
    for (const disposer of this.#disposers.toReversed()) {
      try {
        disposer();
      } catch (error) {
        failure = failed ? new SuppressedErrorFallback(error, failure) : error;
        failed = true;
      }
    }
    this.#disposers = [];
    if (failed) throw failure;
  }

  [Symbol.dispose](): void {
    this.dispose();
  }

  get [Symbol.toStringTag](): string {
    return "DisposableStack";
  }
}

const globals = globalThis as Record<string, unknown>;
if (typeof globals.SuppressedError !== "function") {
  globals.SuppressedError = SuppressedErrorFallback;
}
if (typeof globals.DisposableStack !== "function") {
  globals.DisposableStack = DisposableStackFallback;
}
