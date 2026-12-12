// Firebase resolves a single messaging service. Keep Expo's token and alert handling via inheritance.
const { AndroidConfig, withAndroidManifest } = require("expo/config-plugins");

/** Route FCM data to the native run handler even when JavaScript is suspended. */
module.exports = function withAgentRunNotifications(config) {
  return withAndroidManifest(config, (mod) => {
    const manifest = mod.modResults;
    manifest.manifest.$["xmlns:tools"] = "http://schemas.android.com/tools";
    const application = AndroidConfig.Manifest.getMainApplicationOrThrow(manifest);
    const expo = "expo.modules.notifications.service.ExpoFirebaseMessagingService";
    const runs = "com.kingscode.runs.AgentRunMessagingService";
    application.service = [
      ...(application.service ?? []).filter(
        (service) => ![expo, runs].includes(service.$["android:name"]),
      ),
      { $: { "android:name": expo, "tools:node": "remove" } },
      {
        $: { "android:name": runs, "android:exported": "false" },
        "intent-filter": [
          { action: [{ $: { "android:name": "com.google.firebase.MESSAGING_EVENT" } }] },
        ],
      },
    ];
    return mod;
  });
};
