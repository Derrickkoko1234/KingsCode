# Native push setup

- **iOS.** Enable Push Notifications for `com.kingscode.mobile` and sign with a matching provisioning profile. The Expo plugin supplies the `aps-environment` entitlement. Use the gateway's sandbox APNs endpoint for development tokens and its production endpoint for production tokens. Keep the APNs private key in the gateway.
- **Android.** Add the Firebase Android config for `com.kingscode.mobile` as `apps/mobile/google-services.json` before building. Expo references it when present. Configure the gateway with the same Firebase project and keep the Firebase service-account credentials there.
- **Daemon.** Set `outboundNotifications.gatewayUrl` to the hosted gateway's HTTPS origin. See the [push gateway configuration](../../workers/push-gateway/README.md).
