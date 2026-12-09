// Keeps Android's native WebSocket upgrade on the route the app validated.
const { withMainApplication } = require("expo/config-plugins");

const setup = `    com.facebook.react.modules.websocket.WebSocketModule.setCustomClientBuilder { builder ->
      builder.followRedirects(false)
      builder.callTimeout(6, java.util.concurrent.TimeUnit.SECONDS)
    }`;

/** Applies the transport settings before React Native starts. */
module.exports = function withDaemonWebSocket(config) {
  return withMainApplication(config, (mod) => {
    const { contents, language } = mod.modResults;
    if (contents.includes(setup)) return mod;

    const anchor = "    super.onCreate()";
    if (language !== "kt" || !contents.includes(anchor)) {
      throw new Error(
        "Could not configure the Android daemon WebSocket transport in MainApplication.",
      );
    }
    // React Native only registers the socket after the upgrade. Bound the pending
    // native call even when a background transition closes the JS socket sooner.
    mod.modResults.contents = contents.replace(anchor, `${anchor}\n${setup}`);
    return mod;
  });
};
