const { getDefaultConfig } = require("expo/metro-config");

// Expo discovers the pnpm workspace and resolves package exports and .ts sources.
module.exports = getDefaultConfig(__dirname);
