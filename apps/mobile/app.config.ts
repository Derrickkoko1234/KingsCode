import { existsSync } from "node:fs";
import { resolve } from "node:path";
import type { ConfigContext } from "expo/config";

/** Configures push for signed builds while keeping local Firebase setup optional. */
export default function configure({ config }: ConfigContext) {
  // Both ad hoc and store builds use distribution profiles, even for the dev client.
  if (process.env.APNS_ENVIRONMENT === "production") {
    config.ios = {
      ...config.ios,
      entitlements: { ...config.ios?.entitlements, "aps-environment": "production" },
    };
  }

  const googleServicesFile = process.env.GOOGLE_SERVICES_JSON || "./google-services.json";
  if (existsSync(resolve(__dirname, googleServicesFile))) {
    config.android = { ...config.android, googleServicesFile };
  } else if (
    process.env.EAS_BUILD_PLATFORM === "android" &&
    process.env.EAS_BUILD_PROFILE === "production"
  ) {
    throw new Error("Set GOOGLE_SERVICES_JSON to the Firebase config file in EAS production.");
  }
  return config;
}
