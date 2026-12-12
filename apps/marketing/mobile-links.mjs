// Publish only verified signing identities alongside the static Cloudflare Pages export.
import { mkdirSync, writeFileSync } from "node:fs";

const { APPLE_APP_ID_PREFIX: prefix, ANDROID_SHA256_CERT_FINGERPRINTS: certificates } = process.env;
const bundle = "com.kingscode.mobile";
const directory = "out/.well-known";

if (prefix || certificates) mkdirSync(directory, { recursive: true });
if (prefix) {
  if (!/^[A-Z0-9]{10}$/.test(prefix)) throw new Error("Invalid APPLE_APP_ID_PREFIX");
  const details = [{ appIDs: [`${prefix}.${bundle}`], components: [{ "/": "/pair" }] }];
  writeFileSync(
    `${directory}/apple-app-site-association`,
    JSON.stringify({ applinks: { details } }),
  );
}
if (certificates) {
  const fingerprints = certificates.split(",").map((value) => value.trim().toUpperCase());
  if (fingerprints.some((value) => !/^(?:[A-F0-9]{2}:){31}[A-F0-9]{2}$/.test(value))) {
    throw new Error("Invalid ANDROID_SHA256_CERT_FINGERPRINTS");
  }
  const target = {
    namespace: "android_app",
    package_name: bundle,
    sha256_cert_fingerprints: fingerprints,
  };
  writeFileSync(
    `${directory}/assetlinks.json`,
    JSON.stringify([{ relation: ["delegate_permission/common.handle_all_urls"], target }]),
  );
}
