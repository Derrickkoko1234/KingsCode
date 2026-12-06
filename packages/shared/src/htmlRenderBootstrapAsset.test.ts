import { readFileSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { describe, expect, it } from "vite-plus/test";

import { htmlRenderBootstrapHead } from "./htmlRender.ts";

const ASSET_PATH = fileURLToPath(
  new URL("../../../crates/daemon/src/mcp/tools/html_render_bootstrap.html", import.meta.url),
);

describe("KingsCode daemon html_render bootstrap asset", () => {
  it("matches htmlRenderBootstrapHead (run with UPDATE_HTML_RENDER_BOOTSTRAP=1 to regenerate)", () => {
    const expected = htmlRenderBootstrapHead();
    if (process.env.UPDATE_HTML_RENDER_BOOTSTRAP === "1") {
      writeFileSync(ASSET_PATH, expected);
    }
    expect(readFileSync(ASSET_PATH, "utf8")).toBe(expected);
  });
});
