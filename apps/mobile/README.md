# KingsCode mobile builds

Run `pnpm install --frozen-lockfile` at the repository root. Run Expo and EAS commands from `apps/mobile`. CI uses Node 22, pnpm 12.21.0 and EAS CLI 27.11.0.

| Profile | iOS | Android | Purpose |
| --- | --- | --- | --- |
| development | Ad hoc | APK | Development client with Metro |
| preview | Ad hoc | APK | Standalone device testing |
| production | App Store IPA | AAB | TestFlight and Play internal testing |

## One-time setup

1. Run `eas login` and link the team's KingsCode project with `eas init`. For dynamic config, put the returned project UUID in `expo.extra.eas.projectId` and the Expo account name in `expo.owner` in `app.json`. Confirm with `eas project:info`. Keep the public IDs in version control. Keep tokens, private keys, service accounts and signing files outside Git.
2. For iOS, set `expo.ios.appleTeamId` in `app.json`. Register the App IDs and App Groups below on that team. Enable push on the main app. Expo's [extension plugins](https://docs.expo.dev/build-reference/app-extensions/) declare both targets automatically.
3. Run `eas device:create` for each internal iOS device. Run `eas credentials:configure-build -p ios -e preview` and repeat with `-e production`. Check that the main app and both extensions have matching profiles. Refresh ad hoc profiles when devices change and regenerate affected profiles when capabilities change.
4. For Android, run `eas credentials:configure-build -p android -e production`. Reuse the existing upload keystore for a registered app. For a new app, back up the generated key securely and configure Play App Signing. Use the same keystore for preview. Configure Firebase as described below.
5. For [TestFlight](https://docs.expo.dev/submit/ios/), create the App Store Connect record, add its numeric Apple ID as a **string** at `submit.production.ios.ascAppId` in `eas.json`, and configure the App Store Connect API key with `eas credentials -p ios`. For [Play internal testing](https://docs.expo.dev/submit/android/), create the Play Console app for `com.kingscode.mobile`, configure testers and grant the submission service account access to testing releases. Assign its key to Play submissions with `eas credentials -p android`.
6. Configure the GitHub environment `mobile` with trusted branch restrictions, required reviewers and an `EXPO_TOKEN` secret for the build account. CI uses existing EAS credentials and cannot refresh signing profiles.

| iOS target | Bundle ID | App Groups |
| --- | --- | --- |
| KingsCode | `com.kingscode.mobile` | Both groups below |
| ShareExtension | `com.kingscode.mobile.share-extension` | `group.com.kingscode.mobile` |
| ExpoWidgetsTarget | `com.kingscode.mobile.ExpoWidgetsTarget` | `group.com.kingscode.mobile.widgets` |

## Build and test

Use **Actions → Mobile build** once the workflow is on the default branch. Select the trusted ref, platform and profile. Submission defaults to off. For a local invocation of the same cloud build, run `eas build --profile preview --platform all`.

Start with preview on physical devices. For the first production run, leave submission off. Inspect the signed IPA's two embedded extensions, profiles, App Groups and production APNs entitlement. To submit that exact build, run `eas submit --profile production --platform ios --id BUILD_ID` or use `--platform android` with the Android build ID.

For subsequent production builds, selecting **submit** queues the new build for TestFlight or the Play internal track. Check submission and processing status in EAS and the store consoles. Complete Apple compliance prompts and assign TestFlight testers. Verify pairing, both share flows, widgets, alerts, notification navigation and Live Activities on signed builds.

EAS increments the remote iOS build number and Android version code for production. If the stores already have builds, initialize the counters with `eas build:version:set` before the first build. Bump the marketing version in `app.json` and `package.json` together. OTA updates are disabled. Ship changes through a new binary.

## Native push setup

- **iOS.** The EAS profiles use distribution signing, including ad hoc builds. Set `APNS_TOPIC=com.kingscode.mobile` and `APNS_HOST=api.push.apple.com` on the gateway. Use a separate sandbox gateway for locally development-signed tokens. Keep the APNs private key in the gateway.
- **Android.** Add the Firebase client config for `com.kingscode.mobile` as an EAS **file** variable named `GOOGLE_SERVICES_JSON` in production and each other environment that needs push. The production Android worker fails if the file is missing. Local builds can use the ignored `apps/mobile/google-services.json`. Use the same Firebase project for the gateway and keep the FCM service-account credentials there.
- **Daemon.** Set `outboundNotifications.gatewayUrl` to the hosted gateway's HTTPS origin. See the [push gateway configuration](../../workers/push-gateway/README.md).

## Verified pairing links

In desktop Settings → Connections, use **Copy mobile link** for the selected endpoint. The URL opens `https://kingscode.dev/pair`. The complete daemon link stays in the fragment, and the app asks for confirmation before exchanging the code. The ordinary link and QR scanner still work independently.

Enable Associated Domains for the main iOS App ID and refresh its profiles. On the **marketing site** build, set the following public identifiers and run `pnpm build` from `apps/marketing`.

- `APPLE_APP_ID_PREFIX` is the ten-character prefix from the signed app’s application identifier. Verify the prefix against the provisioning profile.
- `ANDROID_SHA256_CERT_FINGERPRINTS` is a comma-separated list of colon-delimited SHA-256 fingerprints of trusted app signing certificates. Use the Play app signing certificate for Play installations. Add a separate distribution certificate only if its builds should also handle these links.

Each configured platform gets an association file in `out/.well-known`. Verify that `https://kingscode.dev/.well-known/apple-app-site-association` and `https://kingscode.dev/.well-known/assetlinks.json` return JSON directly over HTTPS. Test a link from another app on a fresh install and with KingsCode already open. Keep pairing links out of logs.

## Native features to verify on device

- Rebuild the native app after installing Rive, Nitro, Gesture Handler, Reanimated and Worklets. A full app restart is required to change Rive’s GPU Canvas setting. In Inbox, verify the row below search opens the correct bots across paired machines and shows at most three. Check that idle, sleeping and running bots keep moving after any initial gesture finishes. Reduce Motion switches to the bundled still image. The full directory stays under Machines → Bots.
- Toggle project grouping, relaunch, and confirm the preference persists. Search for a settled thread to check that collapsed groups reveal matching threads. Try the model and effort sheets in both composers. Search with the keyboard open, scroll long lists and test swipe-down and backdrop dismissal. Check attachment selection, queued edits, branch search and staging on small screens.
- With a hardware keyboard focused in the composer, use Command on iOS or Control on Android with Return to send, Shift+Return to queue a follow-up when available, and N to start a thread. Escape dismisses the current input. Plain Return remains available for typing.
- Start a run from Android with notifications enabled. Check its ongoing notification, the input-needed state, and the final status while the app is backgrounded. Tap to return to the same thread. This requires a build with the native notification module and a matching daemon and gateway for remote updates.
- In Changes, stage a single hunk, choose **Staged only**, and confirm the remaining edits stay on the computer after committing. The commit includes everything already staged in that checkout. This requires an updated daemon. Older versions reject the request. Also test **Commit on a new branch** in a disposable repository.
- Try dictation in both composers on iOS and Android 13 or newer with an offline speech language installed. Verify the transcript stays in the draft and that denying microphone access still allows typing.
- In a dev server preview, choose **Enable local preview** and check root-relative assets and hot reload. This opens a loopback listener for just that server. Other apps on the device may reach it while open. Verify it closes when you leave the preview or background the app.
- Rewind a message with an attachment. Check that the draft restores its text and lets you reattach the file. Reverting workspace edits requires a ready checkpoint.
