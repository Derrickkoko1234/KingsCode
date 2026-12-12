// Connect-a-computer flow: full-screen QR scan, manual entry as a fallback, then a confirm
// step that names the computer before its one-time code is spent.
import { CameraView, useCameraPermissions } from "expo-camera";
import { GlassView, isLiquidGlassAvailable } from "expo-glass-effect";
import * as Haptics from "expo-haptics";
import { Stack, useIsFocused, useRouter } from "expo-router";
import { SymbolView, type SFSymbol } from "expo-symbols";
import { useCallback, useEffect, useRef, useState, type ComponentProps } from "react";
import {
  ActivityIndicator,
  Keyboard,
  Linking,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";

import { CapsuleButton, spacing, useBrowserColors, withAlpha } from "../src/browserRows.tsx";
import { discoverPairingMachine } from "../src/daemon.ts";
import { useMobileEnvironments } from "../src/mobileEnvironments.tsx";
import { isPairingLink, resolveMobilePairingTarget, type PairingInput } from "../src/routes.ts";

type Step = "scan" | "manual" | "confirm";
interface Machine {
  readonly label: string;
  readonly address: string;
}

const STEP_TITLES: Record<Step, string> = {
  scan: "Scan pairing code",
  manual: "Enter pairing code",
  confirm: "Confirm computer",
};
const CAMERA_INK = "#ffffff";
const RETICLE_SIZE = 240;

export default function PairScreen() {
  const router = useRouter();
  const isFocused = useIsFocused();
  const colors = useBrowserColors();
  const { incomingPairingUrl, clearIncomingPairingUrl, pair, isLoading, storageError } =
    useMobileEnvironments();
  const [permission, requestPermission] = useCameraPermissions();
  const [step, setStep] = useState<Step>("scan");
  const [address, setAddress] = useState("");
  const [pairingCode, setPairingCode] = useState("");
  const [pendingInput, setPendingInput] = useState<PairingInput | null>(null);
  const [machine, setMachine] = useState<Machine | null>(null);
  const [isDiscovering, setIsDiscovering] = useState(false);
  const [isPairing, setIsPairing] = useState(false);
  const [error, setError] = useState("");
  const canAcceptScan = useRef(true);
  const pairingInProgress = useRef(false);
  const receivedLinkDuringPairing = useRef(false);
  const consumedIncomingUrl = useRef<string | null>(null);
  const hasRequestedCamera = useRef(false);

  // Ask once on arrival so the camera is live without an extra tap; a denial falls back below.
  useEffect(() => {
    if (hasRequestedCamera.current || !permission) return;
    hasRequestedCamera.current = true;
    if (!permission.granted && permission.canAskAgain) void requestPermission();
  }, [permission, requestPermission]);

  /** Validates the input, finds the computer it points at, and moves to the confirm step. */
  const review = useCallback(async (input: PairingInput) => {
    Keyboard.dismiss();
    setError("");
    try {
      resolveMobilePairingTarget(input);
    } catch (invalid) {
      setError(invalid instanceof Error ? invalid.message : "This pairing code is not valid.");
      return false;
    }
    setIsDiscovering(true);
    try {
      const found = await discoverPairingMachine(input);
      setPendingInput(input);
      setMachine(found);
      setStep("confirm");
      return true;
    } catch (unreachable) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setError(
        unreachable instanceof Error ? unreachable.message : "Could not reach that computer.",
      );
      return false;
    } finally {
      setIsDiscovering(false);
    }
  }, []);

  // A pairing link opened from outside the app skips the scanner and goes straight to confirm.
  useEffect(() => {
    if (!incomingPairingUrl) {
      consumedIncomingUrl.current = null;
      return;
    }
    if (!isFocused || consumedIncomingUrl.current === incomingPairingUrl) return;
    consumedIncomingUrl.current = incomingPairingUrl;
    receivedLinkDuringPairing.current = pairingInProgress.current;
    clearIncomingPairingUrl();
    void review({ pairingUrl: incomingPairingUrl });
  }, [clearIncomingPairingUrl, incomingPairingUrl, isFocused, review]);

  async function scanPairingCode(data: string) {
    if (!canAcceptScan.current) return;
    canAcceptScan.current = false;
    const scannedUrl = data.trim();
    if (!isPairingLink(scannedUrl)) {
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
      setError("That QR code isn’t a KingsCode pairing code.");
      // Let the camera settle on another code instead of re-reading this one immediately.
      setTimeout(() => (canAcceptScan.current = true), 1_500);
      return;
    }
    void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    const isReviewing = await review({ pairingUrl: scannedUrl });
    if (!isReviewing) setTimeout(() => (canAcceptScan.current = true), 1_500);
  }

  function reviewManualEntry() {
    const trimmed = address.trim();
    // A pasted pairing link carries its own code.
    void review(
      isPairingLink(trimmed)
        ? { pairingUrl: trimmed }
        : { host: trimmed, pairingCode: pairingCode.trim() },
    );
  }

  async function confirmPairing() {
    if (pairingInProgress.current || !pendingInput) return;
    pairingInProgress.current = true;
    receivedLinkDuringPairing.current = false;
    setIsPairing(true);
    setError("");
    try {
      await pair(pendingInput);
      if (!receivedLinkDuringPairing.current) {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
        router.dismissTo("/");
      }
    } catch (failure) {
      if (!receivedLinkDuringPairing.current) {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error);
        setError(failure instanceof Error ? failure.message : "Could not pair with this computer.");
      }
    } finally {
      pairingInProgress.current = false;
      setIsPairing(false);
    }
  }

  function goTo(next: Step) {
    setError("");
    canAcceptScan.current = next === "scan";
    if (next !== "confirm") {
      setPendingInput(null);
      setMachine(null);
    }
    setStep(next);
  }

  const isPairingBlocked = isLoading || storageError !== null;
  const isAddressLink = isPairingLink(address.trim());
  const canReview = isAddressLink || Boolean(address.trim() && pairingCode.trim());

  return (
    <>
      <Stack.Screen
        options={{
          title: STEP_TITLES[step],
          // The camera stays dark in both appearances, so its title is always light.
          headerTitleStyle: { color: step === "scan" ? CAMERA_INK : colors.text },
        }}
      />
      <Stack.Toolbar placement="left">
        {step === "scan" ? (
          <Stack.Toolbar.Button
            icon="xmark"
            accessibilityLabel="Close"
            disabled={isPairing}
            onPress={() => router.back()}
          />
        ) : (
          <Stack.Toolbar.Button
            icon="chevron.left"
            accessibilityLabel="Back"
            disabled={isPairing}
            onPress={() => goTo(step === "confirm" && address ? "manual" : "scan")}
          />
        )}
      </Stack.Toolbar>

      {step === "scan" ? (
        <View style={styles.camera}>
          {permission?.granted
            ? isFocused && (
                <CameraView
                  style={StyleSheet.absoluteFill}
                  barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
                  onBarcodeScanned={({ data }) => void scanPairingCode(data)}
                  onMountError={() => setError("Could not start the camera.")}
                />
              )
            : // Nothing until the permission state loads, so "Camera is off" never flashes.
              permission && (
                <View style={styles.cameraOff}>
                  <SymbolView name="camera.fill" size={40} tintColor={withAlpha("#ffffff", 0.7)} />
                  <Text style={styles.cameraOffTitle}>Camera is off</Text>
                  <Text style={styles.cameraHint}>
                    Allow camera access to scan the code, or enter it by hand.
                  </Text>
                  <CameraPill
                    icon={permission.canAskAgain ? "camera" : "gear"}
                    title={permission.canAskAgain ? "Allow camera" : "Open Settings"}
                    onPress={() => {
                      if (permission.canAskAgain) void requestPermission();
                      else void Linking.openSettings().catch(() => {});
                    }}
                  />
                </View>
              )}
          {permission?.granted && (
            <View pointerEvents="none" style={styles.reticleLayer}>
              <View style={styles.reticle} />
            </View>
          )}
          <View style={styles.cameraFoot}>
            {isDiscovering ? (
              <View style={styles.status}>
                <ActivityIndicator color={CAMERA_INK} />
                <Text style={styles.cameraHint}>Finding your computer…</Text>
              </View>
            ) : error ? (
              <Text accessibilityRole="alert" style={[styles.cameraHint, styles.cameraError]}>
                {error}
              </Text>
            ) : (
              <Text style={styles.cameraHint}>
                Point at the pairing code in KingsCode on your computer.{"\n"}
                You’ll find it in Settings → Connections.
              </Text>
            )}
            <CameraPill
              icon="keyboard"
              title="Enter code manually"
              onPress={() => goTo("manual")}
            />
          </View>
        </View>
      ) : (
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          automaticallyAdjustKeyboardInsets
          keyboardShouldPersistTaps="handled"
          style={{ backgroundColor: colors.background }}
          contentContainerStyle={styles.form}
        >
          {step === "manual" ? (
            <>
              <View
                style={[
                  styles.group,
                  {
                    backgroundColor: colors.card,
                    borderColor: error ? colors.danger : "transparent",
                  },
                ]}
              >
                <FieldRow
                  label="Address"
                  placeholder="192.168.1.20:3773 or pairing link"
                  keyboardType="url"
                  value={address}
                  onChangeText={(value) => {
                    setAddress(value);
                    setError("");
                  }}
                />
                {!isAddressLink && (
                  <>
                    <View style={[styles.separator, { backgroundColor: colors.line }]} />
                    <FieldRow
                      label="Code"
                      placeholder="Pairing code"
                      value={pairingCode}
                      returnKeyType="go"
                      onChangeText={(value) => {
                        setPairingCode(value);
                        setError("");
                      }}
                      onSubmitEditing={() => {
                        if (canReview && !isDiscovering) reviewManualEntry();
                      }}
                    />
                  </>
                )}
              </View>
              <Text
                accessibilityRole={error ? "alert" : undefined}
                accessibilityLiveRegion="polite"
                style={[styles.footnote, { color: error ? colors.danger : colors.muted }]}
              >
                {error ||
                  "Use the address and code from Settings → Connections on your computer, or paste the whole pairing link. Works on your local network or tailnet."}
              </Text>
              <CapsuleButton
                title={isDiscovering ? "Finding computer…" : "Continue"}
                isLoading={isDiscovering}
                disabled={!canReview}
                onPress={reviewManualEntry}
              />
              <CapsuleButton
                title="Scan instead"
                icon="qrcode.viewfinder"
                prominent={false}
                onPress={() => goTo("scan")}
              />
            </>
          ) : (
            machine && (
              <>
                <View style={[styles.machineCard, { backgroundColor: colors.card }]}>
                  <View
                    style={[
                      styles.machineIcon,
                      { backgroundColor: withAlpha(colors.accent, 0.12) },
                    ]}
                  >
                    <SymbolView
                      name="desktopcomputer"
                      size={34}
                      weight="medium"
                      tintColor={colors.accent}
                    />
                  </View>
                  <Text
                    accessibilityRole="header"
                    style={[styles.machineTitle, { color: colors.text }]}
                  >
                    Pair with {machine.label}?
                  </Text>
                  <View style={[styles.detailRow, { borderColor: colors.line }]}>
                    <Text style={[styles.detailLabel, { color: colors.muted }]}>Address</Text>
                    <Text
                      selectable
                      numberOfLines={1}
                      style={[styles.detailValue, { color: colors.text }]}
                    >
                      {machine.address}
                    </Text>
                  </View>
                </View>
                <View style={styles.warning}>
                  <SymbolView name="checkmark.shield.fill" size={16} tintColor={colors.muted} />
                  <Text style={[styles.warningText, { color: colors.muted }]}>
                    Only pair with a computer you trust. This phone will be able to read and run its
                    threads.
                  </Text>
                </View>
                {(error || storageError) && (
                  <Text
                    accessibilityRole="alert"
                    style={[styles.footnote, { color: colors.danger }]}
                  >
                    {error || storageError}
                  </Text>
                )}
                <CapsuleButton
                  title={isPairing ? "Pairing…" : "Pair"}
                  isLoading={isPairing}
                  disabled={isPairingBlocked}
                  onPress={() => void confirmPairing()}
                />
                <CapsuleButton
                  title="Cancel"
                  prominent={false}
                  disabled={isPairing}
                  onPress={() => goTo("scan")}
                />
              </>
            )
          )}
        </ScrollView>
      )}
    </>
  );
}

/** A translucent capsule over the camera; real Liquid Glass where the OS has it. */
function CameraPill({
  icon,
  title,
  onPress,
}: {
  readonly icon: SFSymbol;
  readonly title: string;
  readonly onPress: () => void;
}) {
  const content = (
    <>
      <SymbolView name={icon} size={16} weight="semibold" tintColor={CAMERA_INK} />
      <Text style={styles.pillLabel}>{title}</Text>
    </>
  );
  return (
    <Pressable accessibilityRole="button" accessibilityLabel={title} onPress={onPress}>
      {isLiquidGlassAvailable() ? (
        <GlassView isInteractive colorScheme="dark" style={styles.pill}>
          {content}
        </GlassView>
      ) : (
        <View style={[styles.pill, { backgroundColor: "rgba(255, 255, 255, 0.18)" }]}>
          {content}
        </View>
      )}
    </Pressable>
  );
}

/** One labelled input row inside the grouped manual-entry card. */
function FieldRow({
  label,
  ...inputProps
}: Omit<ComponentProps<typeof TextInput>, "accessibilityLabel" | "style"> & {
  readonly label: string;
}) {
  const colors = useBrowserColors();
  return (
    <View style={styles.field}>
      <Text
        accessibilityElementsHidden
        importantForAccessibility="no-hide-descendants"
        style={[styles.fieldLabel, { color: colors.muted }]}
      >
        {label}
      </Text>
      <TextInput
        {...inputProps}
        accessibilityLabel={label}
        autoCapitalize="none"
        autoCorrect={false}
        autoComplete="off"
        placeholderTextColor={withAlpha(colors.muted, 0.6)}
        style={[styles.fieldInput, { color: colors.text }]}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  camera: { flex: 1, backgroundColor: "#000000" },
  cameraOff: {
    ...StyleSheet.absoluteFill,
    alignItems: "center",
    justifyContent: "center",
    gap: spacing.md,
    paddingHorizontal: spacing.xxl,
    paddingBottom: 160,
  },
  cameraOffTitle: { color: CAMERA_INK, fontSize: 20, fontWeight: "700" },
  reticleLayer: {
    ...StyleSheet.absoluteFill,
    alignItems: "center",
    justifyContent: "center",
    paddingBottom: 120,
  },
  reticle: {
    width: RETICLE_SIZE,
    height: RETICLE_SIZE,
    borderRadius: 36,
    borderCurve: "continuous",
    borderWidth: 3,
    borderColor: "rgba(255, 255, 255, 0.85)",
  },
  cameraFoot: {
    position: "absolute",
    left: 0,
    right: 0,
    bottom: 0,
    alignItems: "center",
    gap: spacing.lg,
    paddingHorizontal: spacing.xl,
    paddingTop: spacing.xl,
    paddingBottom: 56,
  },
  cameraHint: {
    color: CAMERA_INK,
    fontSize: 15,
    lineHeight: 21,
    fontWeight: "500",
    textAlign: "center",
  },
  cameraError: {
    overflow: "hidden",
    borderRadius: 14,
    paddingHorizontal: spacing.md,
    paddingVertical: spacing.sm,
    backgroundColor: "rgba(215, 0, 21, 0.55)",
  },
  status: { flexDirection: "row", alignItems: "center", gap: spacing.sm },
  pill: {
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.sm,
    minHeight: 48,
    paddingHorizontal: 22,
    borderRadius: 999,
    overflow: "hidden",
  },
  pillLabel: { color: CAMERA_INK, fontSize: 16, fontWeight: "600" },
  form: { gap: spacing.lg, padding: spacing.lg, paddingBottom: spacing.xxl },
  group: {
    overflow: "hidden",
    borderRadius: 22,
    borderCurve: "continuous",
    borderWidth: 1,
  },
  separator: { height: StyleSheet.hairlineWidth, marginLeft: spacing.lg },
  field: {
    minHeight: 52,
    flexDirection: "row",
    alignItems: "center",
    gap: spacing.md,
    paddingHorizontal: spacing.lg,
  },
  fieldLabel: { width: 72, fontSize: 16 },
  fieldInput: { flex: 1, minHeight: 52, fontSize: 16 },
  footnote: { fontSize: 13, lineHeight: 18, paddingHorizontal: spacing.xs },
  machineCard: {
    alignItems: "center",
    gap: spacing.md,
    borderRadius: 26,
    borderCurve: "continuous",
    padding: spacing.xl,
  },
  machineIcon: {
    width: 72,
    height: 72,
    borderRadius: 22,
    borderCurve: "continuous",
    alignItems: "center",
    justifyContent: "center",
  },
  machineTitle: { fontSize: 22, fontWeight: "700", textAlign: "center" },
  detailRow: {
    alignSelf: "stretch",
    flexDirection: "row",
    justifyContent: "space-between",
    gap: spacing.md,
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingTop: spacing.md,
    marginTop: spacing.xs,
  },
  detailLabel: { fontSize: 15 },
  detailValue: { flexShrink: 1, fontSize: 15, fontWeight: "500" },
  warning: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: spacing.sm,
    paddingHorizontal: spacing.xs,
  },
  warningText: { flex: 1, fontSize: 13, lineHeight: 18 },
});
