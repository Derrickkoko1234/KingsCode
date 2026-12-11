import { existsSync } from "node:fs";
import { join } from "node:path";
import type { ConfigContext } from "expo/config";

/** Wires Firebase into Android builds when the owner supplies the app's config. */
export default function configure({ config }: ConfigContext) {
  const googleServicesFile = "./google-services.json";
  if (existsSync(join(__dirname, googleServicesFile))) {
    return { ...config, android: { ...config.android, googleServicesFile } };
  }
  return config;
}
