import AsyncStorage from "@react-native-async-storage/async-storage";
import { isRunningInExpoGo, PermissionStatus } from "expo";
import * as Linking from "expo-linking";
import * as Notifications from "expo-notifications";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Alert, Platform } from "react-native";

import { updateDaemonPushRegistration } from "./daemon.ts";
import { subscribeAppActive } from "./mobileKingsCodePlatform.ts";
import {
  diffPushRegistrations,
  needsPushSystemSettings,
  samePushRegistration,
  shouldOfferPushAlerts,
  type PushAlertPreference,
  type PushRegistration,
} from "./pushAlerts.ts";
import type { SavedEnvironment } from "./savedEnvironments.ts";

const PREFERENCE_KEY = "kingscode.push-alerts.v1";
const ANDROID_CHANNEL = "alerts";
const platform = isRunningInExpoGo()
  ? null
  : Platform.OS === "ios"
    ? "apns"
    : Platform.OS === "android"
      ? "fcm"
      : null;

if (platform) {
  Notifications.setNotificationHandler({
    // Foreground activity already has in-app alerts and an Inbox badge.
    handleNotification: async () => ({
      shouldShowBanner: false,
      shouldShowList: false,
      shouldPlaySound: false,
      shouldSetBadge: false,
    }),
  });
}

type Permission = Notifications.NotificationPermissionsStatus;

function allowsPush(permission: Permission) {
  return (
    permission.status === PermissionStatus.GRANTED ||
    permission.ios?.status === Notifications.IosAuthorizationStatus.PROVISIONAL
  );
}

function requiresSystemSettings(
  permission: Permission,
  preference: PushAlertPreference | undefined,
) {
  return (
    !allowsPush(permission) &&
    needsPushSystemSettings(
      {
        denied: permission.status === PermissionStatus.DENIED,
        canAskAgain: permission.canAskAgain,
      },
      preference,
      platform === "fcm",
    )
  );
}

async function ensureAndroidChannel() {
  if (platform === "fcm") {
    await Notifications.setNotificationChannelAsync(ANDROID_CHANNEL, {
      name: "KingsCode alerts",
      importance: Notifications.AndroidImportance.DEFAULT,
    });
  }
}

async function applyRegistration(environment: SavedEnvironment, registration: PushRegistration) {
  if (!platform) return false;
  const controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), 15_000);
  try {
    return await updateDaemonPushRegistration(
      environment,
      platform,
      registration,
      controller.signal,
    );
  } catch {
    // Keep failed writes unconfirmed so the next foreground or connection can retry.
    return false;
  } finally {
    clearTimeout(timeout);
  }
}

/** Owns device-wide push consent and reconciles it with each saved machine. */
export function usePushAlerts(
  environments: readonly SavedEnvironment[],
  firstPairingCompleted: boolean,
  pairingScreenOpen: boolean,
) {
  const [preference, setPreference] = useState<PushAlertPreference>();
  const [permission, setPermission] = useState<Permission>();
  const [token, setToken] = useState<NonNullable<PushRegistration>>();
  const [foreground, setForeground] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const changingPreference = useRef(false);
  const offeredAfterPairing = useRef(false);
  const confirmed = useRef(new WeakMap<SavedEnvironment, PushRegistration>()).current;
  const forgetting = useRef(new Set<string>()).current;
  const pending = useRef(
    new Map<
      string,
      {
        readonly environment: SavedEnvironment;
        readonly desired: PushRegistration;
        readonly operation: Promise<void>;
      }
    >(),
  ).current;
  const desired =
    preference === "disabled" || (preference === "enabled" && permission && !allowsPush(permission))
      ? null
      : preference === "enabled" && permission && allowsPush(permission)
        ? token
        : undefined;
  const latest = useRef({ desired, environments });

  useLayoutEffect(() => {
    latest.current = { desired, environments };
  }, [desired, environments]);

  const syncMachine = useCallback(
    (environment: SavedEnvironment) => {
      const { desired } = latest.current;
      if (desired === undefined || forgetting.has(environment.id)) return;
      const previous = pending.get(environment.id);
      if (previous?.environment === environment && samePushRegistration(previous.desired, desired))
        return;

      // Serialize writes so a slow POST cannot overtake a token replacement or a DELETE.
      const operation = (previous?.operation ?? Promise.resolve()).then(async () => {
        if (
          forgetting.has(environment.id) ||
          !latest.current.environments.includes(environment) ||
          !samePushRegistration(latest.current.desired, desired) ||
          diffPushRegistrations([environment], desired, confirmed).length === 0
        )
          return;
        if (await applyRegistration(environment, desired)) confirmed.set(environment, desired);
        else confirmed.delete(environment);
      });
      pending.set(environment.id, { environment, desired, operation });
      void operation.then(() => {
        if (pending.get(environment.id)?.operation === operation) pending.delete(environment.id);
      });
    },
    [confirmed, forgetting, pending],
  );

  useEffect(() => {
    for (const environment of environments) syncMachine(environment);
  }, [desired, environments, foreground, syncMachine]);

  useEffect(() => {
    if (!platform) return;
    let mounted = true;
    void AsyncStorage.getItem(PREFERENCE_KEY).then(
      (value) => {
        if (mounted)
          setPreference(
            value === "enabled" || value === "disabled" || value === "skipped" ? value : null,
          );
      },
      () => {
        if (mounted) {
          setPreference("skipped");
          setError("Could not read the push alert setting.");
        }
      },
    );
    const unsubscribe = subscribeAppActive((active) => {
      if (active) setForeground((revision) => revision + 1);
    });
    return () => {
      mounted = false;
      unsubscribe();
    };
  }, []);

  useEffect(() => {
    if (!platform) return;
    let mounted = true;
    void Notifications.getPermissionsAsync().then(
      (result) => {
        if (mounted && !changingPreference.current) setPermission(result);
      },
      () => {
        if (mounted) setError("Could not read notification permission.");
      },
    );
    return () => {
      mounted = false;
    };
  }, [foreground]);

  const canRegister =
    preference === "enabled" && permission !== undefined && allowsPush(permission);
  useEffect(() => {
    if (!platform || !canRegister) {
      setToken(undefined);
      return;
    }
    let mounted = true;
    let receivedToken = false;
    function acceptToken(nativeToken: Notifications.DevicePushToken) {
      const tokenPlatform =
        nativeToken.type === "ios" ? "apns" : nativeToken.type === "android" ? "fcm" : null;
      if (
        !mounted ||
        !tokenPlatform ||
        tokenPlatform !== platform ||
        typeof nativeToken.data !== "string" ||
        !nativeToken.data
      )
        return;
      receivedToken = true;
      const registration = { platform: tokenPlatform, token: nativeToken.data } as const;
      setToken((previous) =>
        samePushRegistration(previous, registration) ? previous : registration,
      );
      setError(undefined);
    }
    const subscription = Notifications.addPushTokenListener(acceptToken);
    void ensureAndroidChannel()
      .then(() => Notifications.getDevicePushTokenAsync())
      .then(
        (result) => {
          if (!receivedToken) acceptToken(result);
        },
        () => {
          if (mounted && !receivedToken) setError("Could not get a device push token.");
        },
      );
    return () => {
      mounted = false;
      subscription.remove();
    };
  }, [canRegister, foreground]);

  const changePreference = useCallback(
    async (next: NonNullable<PushAlertPreference>) => {
      if (!platform || changingPreference.current) return;
      changingPreference.current = true;
      setBusy(true);
      setError(undefined);
      try {
        let openSettings = false;
        if (next === "enabled") {
          await ensureAndroidChannel(); // Android needs a channel before the system can prompt.
          let current = await Notifications.getPermissionsAsync();
          openSettings = requiresSystemSettings(current, preference);
          if (!openSettings && !allowsPush(current))
            current = await Notifications.requestPermissionsAsync();
          setPermission(current);
        }
        await AsyncStorage.setItem(PREFERENCE_KEY, next);
        setPreference(next);
        if (openSettings) await Linking.openSettings();
      } catch {
        setError("Could not update push alerts. Try again.");
      } finally {
        setBusy(false);
        changingPreference.current = false;
      }
    },
    [preference],
  );

  useEffect(() => {
    if (
      !platform ||
      offeredAfterPairing.current ||
      !shouldOfferPushAlerts(firstPairingCompleted, pairingScreenOpen, preference)
    )
      return;
    offeredAfterPairing.current = true;
    Alert.alert(
      "Enable push alerts?",
      "Get alerts like “Approval needed” and “Run finished” while KingsCode is closed. Alerts never include your prompts, code, or project names.",
      [
        { text: "Not now", style: "cancel", onPress: () => void changePreference("skipped") },
        { text: "Enable alerts", onPress: () => void changePreference("enabled") },
      ],
    );
  }, [changePreference, firstPairingCompleted, pairingScreenOpen, preference]);

  async function releaseRegistration(
    environment: SavedEnvironment,
    updatePairing: () => Promise<void>,
    reachableEnvironment?: SavedEnvironment,
  ) {
    forgetting.add(environment.id);
    try {
      await pending.get(environment.id)?.operation;
      const mayHaveRegistration = preference === "enabled" || preference === "disabled";
      if (mayHaveRegistration && reachableEnvironment && confirmed.get(environment) !== null) {
        if (await applyRegistration(reachableEnvironment, null)) confirmed.set(environment, null);
        else confirmed.delete(environment);
      }
      await updatePairing();
    } catch (failure) {
      forgetting.delete(environment.id);
      syncMachine(environment);
      throw failure;
    } finally {
      forgetting.delete(environment.id);
    }
  }

  return {
    available: platform !== null,
    liveActivityPushEnabled:
      preference === undefined || (preference === "enabled" && permission === undefined)
        ? undefined
        : canRegister,
    preference,
    blocked: permission !== undefined && requiresSystemSettings(permission, preference),
    busy,
    error,
    changePreference,
    syncMachine,
    releaseRegistration,
  };
}
