const assert = require("node:assert/strict");
const { execFileSync } = require("node:child_process");
const { test } = require("node:test");
const { getConfig } = require("expo/config");
const { build, submit } = require("./eas.json");

test("store builds provision both extensions and production push", () => {
  const output = execFileSync(
    process.execPath,
    [require.resolve("expo/bin/cli"), "config", "--type", "introspect", "--json"],
    { env: { ...process.env, ...build.production.ios.env }, encoding: "utf8" },
  );
  const { ios, extra, _internal } = JSON.parse(output);
  const { infoPlist } = _internal.modResults.ios;
  assert.ok(infoPlist.NSMicrophoneUsageDescription);
  assert.ok(infoPlist.NSSpeechRecognitionUsageDescription);
  const permissions = _internal.modResults.android.manifest.manifest["uses-permission"];
  assert.ok(
    permissions.some(
      ({ $ }) =>
        $["android:name"] === "android.permission.RECORD_AUDIO" && $["tools:node"] !== "remove",
    ),
  );
  assert.ok(
    ios.entitlements["com.apple.developer.associated-domains"].includes("applinks:kingscode.dev"),
  );
  const [application] = _internal.modResults.android.manifest.manifest.application;
  assert.ok(
    application.activity.some((activity) =>
      activity["intent-filter"]?.some(
        (filter) =>
          filter.$?.["android:autoVerify"] === "true" &&
          filter.data?.some(
            ({ $ }) =>
              $["android:scheme"] === "https" &&
              $["android:host"] === "kingscode.dev" &&
              $["android:path"] === "/pair",
          ),
      ),
    ),
  );
  const messaging = application.service.filter((service) =>
    service["intent-filter"]?.some((filter) =>
      filter.action?.some(({ $ }) => $["android:name"] === "com.google.firebase.MESSAGING_EVENT"),
    ),
  );
  assert.deepEqual(
    messaging.map(({ $ }) => $["android:name"]),
    ["com.kingscode.runs.AgentRunMessagingService"],
  );
  assert.equal(messaging[0].$["android:exported"], "false");
  const groups = "com.apple.security.application-groups";
  assert.equal(ios.entitlements["aps-environment"], "production");
  const extensions = extra.eas.build.experimental.ios.appExtensions;
  assert.equal(extensions.length, 2);
  for (const [name, suffix, group] of [
    ["ShareExtension", "share-extension", "group.com.kingscode.mobile"],
    ["ExpoWidgetsTarget", "ExpoWidgetsTarget", "group.com.kingscode.mobile.widgets"],
  ]) {
    const extension = extensions.find((item) => item.targetName === name);
    assert.equal(extension.bundleIdentifier, `${ios.bundleIdentifier}.${suffix}`);
    assert.deepEqual(extension.entitlements[groups], [group]);
    assert.ok(ios.entitlements[groups].includes(group));
  }
});

test("Android production requires the Firebase file on the EAS worker", (context) => {
  const original = process.env;
  context.after(() => {
    process.env = original;
  });
  process.env = {
    ...original,
    EAS_BUILD_PLATFORM: "android",
    EAS_BUILD_PROFILE: "production",
    GOOGLE_SERVICES_JSON: "./missing-firebase-config.json",
  };
  assert.throws(() => getConfig(__dirname), /Set GOOGLE_SERVICES_JSON/);
  const file = require.resolve("./app.json");
  process.env.GOOGLE_SERVICES_JSON = file;
  assert.equal(getConfig(__dirname).exp.android.googleServicesFile, file);
});

test("Google Play submissions stay on the internal testing track", () => {
  assert.equal(submit.production.android.track, "internal");
});
