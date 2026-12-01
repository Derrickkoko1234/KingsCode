// Shared Vitest config for workspace packages. Each package's `test` script runs
// `vp test run --config ../../vite.config.ts --dir .` from its own directory, so setup file paths
// are relative to that directory and assume packages are siblings under `packages/`.
import "vite-plus/test/config";
import { defineConfig } from "vite-plus";

export default defineConfig({
  test: {
    environment: "node",
    // Same limits as client-runtime and web unit: some tests process large outputs and the
    // default 5s is too tight when the suite runs in parallel.
    hookTimeout: 15_000,
    testTimeout: 15_000,
    setupFiles: [
      "../shared/src/testing/longTempDir.ts",
      "../shared/src/testing/providerEnv.ts",
      "../shared/src/testing/gitEnv.ts",
    ],
  },
});
