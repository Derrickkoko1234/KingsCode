import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { relative } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

test("Metro bundles the installed terminal assets as offline strings", async () => {
  const require = createRequire(import.meta.url);
  const projectRoot = fileURLToPath(new URL("..", import.meta.url));
  const config: {
    readonly transformerPath: string;
    readonly transformer: unknown;
  } = require("../metro.config.js");
  const transformer: {
    transform(
      config: unknown,
      projectRoot: string,
      filename: string,
      data: Buffer,
      options: object,
    ): Promise<{ readonly output: readonly { data: { code: string } }[] }>;
  } = require(config.transformerPath);

  for (const asset of [
    "@xterm/xterm/lib/xterm.js",
    "@xterm/xterm/css/xterm.css",
    "@xterm/addon-fit/lib/addon-fit.js",
  ]) {
    const path = require.resolve(asset);
    const data = readFileSync(path);
    const { output } = await transformer.transform(
      config.transformer,
      projectRoot,
      relative(projectRoot, path),
      data,
      { platform: "ios", type: "module", dev: false, minify: false, customTransformOptions: {} },
    );
    assert.ok(output[0]);
    const module = { exports: undefined };
    runInNewContext(output[0].data.code, {
      __d(factory: (...args: unknown[]) => void) {
        factory(undefined, undefined, undefined, undefined, module, module.exports);
      },
    });
    assert.equal(module.exports, data.toString("utf8"));
  }
});
