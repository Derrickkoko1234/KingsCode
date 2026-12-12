// Ships browser assets as strings for offline WebView pages: xterm for the terminal and pele
// (the desktop's Mermaid renderer) for diagrams.
const path = require("node:path");
const { unstable_transformerPath } = require("expo/metro-config");
const expoTransformer = require(unstable_transformerPath);

const webViewAssets = new Set([
  require.resolve("@xterm/xterm/lib/xterm.js"),
  require.resolve("@xterm/xterm/css/xterm.css"),
  require.resolve("@xterm/addon-fit/lib/addon-fit.js"),
  require.resolve("pele/global"),
]);

/** Exports these files' source text while delegating every other module unchanged. */
module.exports = {
  ...expoTransformer,
  transform(config, projectRoot, filename, data, options) {
    if (!webViewAssets.has(path.resolve(projectRoot, filename))) {
      return expoTransformer.transform(config, projectRoot, filename, data, options);
    }
    const source = `module.exports = ${JSON.stringify(data.toString("utf8"))};`;
    return expoTransformer.transform(
      config,
      projectRoot,
      `${filename}.js`,
      Buffer.from(source),
      options,
    );
  },
};
