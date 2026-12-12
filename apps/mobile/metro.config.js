const { getDefaultConfig } = require("expo/metro-config");

// Expo discovers the pnpm workspace and resolves package exports and .ts sources.
const config = getDefaultConfig(__dirname);
config.resolver.assetExts.push("riv");
config.transformerPath = require.resolve("./plugins/terminalAssetTransformer");
module.exports = config;
