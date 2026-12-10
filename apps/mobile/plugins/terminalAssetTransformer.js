// Ships xterm's browser assets as strings for the terminal WebView's offline page.
const path = require("node:path");
const { unstable_transformerPath } = require("expo/metro-config");
const expoTransformer = require(unstable_transformerPath);

const terminalAssets = new Set([
  require.resolve("@xterm/xterm/lib/xterm.js"),
  require.resolve("@xterm/xterm/css/xterm.css"),
  require.resolve("@xterm/addon-fit/lib/addon-fit.js"),
]);

/** Bypasses Expo's CSS handling for xterm while delegating every other module unchanged. */
module.exports = {
  ...expoTransformer,
  transform(config, projectRoot, filename, data, options) {
    if (!terminalAssets.has(path.resolve(projectRoot, filename))) {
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
