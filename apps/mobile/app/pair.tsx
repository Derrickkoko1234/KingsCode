import { CameraView, useCameraPermissions } from "expo-camera";
import { useIsFocused, useRouter } from "expo-router";
import { useEffect, useRef, useState } from "react";
import { Button, Keyboard, Linking, ScrollView, StyleSheet, Text, TextInput } from "react-native";

import { useMobileEnvironments } from "../src/mobileEnvironments";
import { resolveMobilePairingTarget } from "../src/routes";

export default function PairScreen() {
  const router = useRouter();
  const isFocused = useIsFocused();
  const { incomingPairingUrl, clearIncomingPairingUrl, pair, isLoading, storageError } =
    useMobileEnvironments();
  const [permission, requestPermission, getPermission] = useCameraPermissions();
  const [pairingUrl, setPairingUrl] = useState("");
  const [host, setHost] = useState("");
  const [pairingCode, setPairingCode] = useState("");
  const [isPairing, setIsPairing] = useState(false);
  const [isRequestingCamera, setIsRequestingCamera] = useState(false);
  const [isScanning, setIsScanning] = useState(false);
  const [error, setError] = useState("");
  const canAcceptScan = useRef(false);
  const pairingInProgress = useRef(false);
  const receivedLinkDuringPairing = useRef(false);
  const consumedIncomingUrl = useRef<string | null>(null);

  useEffect(() => {
    if (!incomingPairingUrl) {
      consumedIncomingUrl.current = null;
      return;
    }
    if (!isFocused || consumedIncomingUrl.current === incomingPairingUrl) return;
    consumedIncomingUrl.current = incomingPairingUrl;

    receivedLinkDuringPairing.current = pairingInProgress.current;
    canAcceptScan.current = false;
    setIsScanning(false);
    setPairingUrl(incomingPairingUrl);
    setError("");
    clearIncomingPairingUrl();
  }, [clearIncomingPairingUrl, incomingPairingUrl, isFocused]);

  async function openScanner() {
    Keyboard.dismiss();
    setError("");
    setIsRequestingCamera(true);
    try {
      const currentPermission = await getPermission();
      const access =
        !currentPermission.granted && currentPermission.canAskAgain
          ? await requestPermission()
          : currentPermission;
      if (access.granted) {
        canAcceptScan.current = true;
        setIsScanning(true);
      } else {
        setError("Camera access is needed to scan a QR code. You can still enter pairing details.");
      }
    } catch {
      setError("Could not access the camera.");
    } finally {
      setIsRequestingCamera(false);
    }
  }

  function closeScanner() {
    canAcceptScan.current = false;
    setIsScanning(false);
  }

  function scanPairingUrl(data: string) {
    if (!canAcceptScan.current) return;
    closeScanner();

    const scannedUrl = data.trim();
    try {
      resolveMobilePairingTarget({ pairingUrl: scannedUrl });
    } catch {
      setError("This QR code does not contain a valid pairing link.");
      return;
    }

    setError("");
    setPairingUrl(scannedUrl);
  }

  async function submitPairing() {
    if (pairingInProgress.current) return;

    const url = pairingUrl.trim();
    const input = url
      ? { pairingUrl: url }
      : { host: host.trim(), pairingCode: pairingCode.trim() };

    pairingInProgress.current = true;
    receivedLinkDuringPairing.current = false;
    Keyboard.dismiss();
    setIsPairing(true);
    setError("");
    try {
      await pair(input);
      setPairingCode("");
      if (!receivedLinkDuringPairing.current) {
        setPairingUrl("");
        router.dismissTo("/settings");
      }
    } catch (error) {
      if (!receivedLinkDuringPairing.current) {
        setError(error instanceof Error ? error.message : "Could not pair the machine.");
      }
    } finally {
      pairingInProgress.current = false;
      setIsPairing(false);
    }
  }

  const hasPairingUrl = Boolean(pairingUrl.trim());
  const canSubmit = hasPairingUrl || Boolean(host.trim() && pairingCode.trim());

  return (
    <ScrollView contentContainerStyle={styles.content} keyboardShouldPersistTaps="handled">
      {isScanning && isFocused && permission?.granted ? (
        <>
          <Text>Point the camera at the machine’s pairing QR code.</Text>
          <CameraView
            style={styles.camera}
            barcodeScannerSettings={{ barcodeTypes: ["qr"] }}
            onBarcodeScanned={({ data }) => scanPairingUrl(data)}
            onMountError={() => {
              closeScanner();
              setError("Could not start the camera.");
            }}
          />
          <Button title="Close scanner" onPress={closeScanner} />
        </>
      ) : (
        <>
          <Button
            title="Scan QR code"
            disabled={isPairing || isRequestingCamera}
            onPress={openScanner}
          />
          {permission && !permission.granted && !permission.canAskAgain && (
            <Button
              title="Open camera settings"
              onPress={() => {
                void Linking.openSettings().catch(() =>
                  setError("Could not open device settings."),
                );
              }}
            />
          )}
        </>
      )}
      <Text>Pairing link</Text>
      <TextInput
        accessibilityLabel="Pairing link"
        autoCapitalize="none"
        autoCorrect={false}
        autoComplete="off"
        editable={!isPairing}
        secureTextEntry
        style={styles.input}
        value={pairingUrl}
        onChangeText={setPairingUrl}
      />
      {hasPairingUrl ? (
        <Button title="Clear pairing link" disabled={isPairing} onPress={() => setPairingUrl("")} />
      ) : (
        <>
          <Text>Machine host</Text>
          <TextInput
            accessibilityLabel="Machine host"
            autoCapitalize="none"
            autoCorrect={false}
            editable={!isPairing}
            keyboardType="url"
            style={styles.input}
            value={host}
            onChangeText={setHost}
          />
          <Text>Pairing code</Text>
          <TextInput
            accessibilityLabel="Pairing code"
            autoCapitalize="none"
            autoCorrect={false}
            autoComplete="off"
            editable={!isPairing}
            secureTextEntry
            style={styles.input}
            value={pairingCode}
            onChangeText={setPairingCode}
          />
        </>
      )}
      {(error || storageError) && <Text accessibilityRole="alert">{error || storageError}</Text>}
      <Button
        title={isPairing ? "Pairing…" : "Pair"}
        disabled={
          !canSubmit ||
          isPairing ||
          isScanning ||
          isRequestingCamera ||
          isLoading ||
          storageError !== null
        }
        onPress={submitPairing}
      />
      <Button title="Cancel" disabled={isPairing} onPress={() => router.dismissTo("/settings")} />
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: { padding: 16, gap: 12 },
  input: { borderColor: "#767676", borderWidth: 1, borderRadius: 6, minHeight: 48, padding: 10 },
  camera: { height: 250 },
});
