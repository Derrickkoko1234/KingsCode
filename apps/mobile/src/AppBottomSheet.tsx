import BottomSheet, {
  BottomSheetBackdrop,
  type BottomSheetBackdropProps,
} from "@gorhom/bottom-sheet";
import type { ReactNode } from "react";
import { Modal, useWindowDimensions } from "react-native";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { spacing, useBrowserColors } from "./browserRows.tsx";

const gitSnapPoints = ["70%", "92%"];

function Backdrop(props: BottomSheetBackdropProps) {
  return (
    <BottomSheetBackdrop
      {...props}
      appearsOnIndex={0}
      disappearsOnIndex={-1}
      pressBehavior="close"
      accessibilityLabel="Close sheet"
      opacity={0.38}
    />
  );
}

/**
 * The native modal keeps the sheet above presented routes such as New thread.
 * Android gives each modal a separate window, so gestures need a root here too.
 */
export function AppBottomSheet({
  children,
  onClose,
  size = "regular",
}: {
  readonly children: ReactNode;
  readonly onClose: () => void;
  readonly size?: "compact" | "regular" | "expandable";
}) {
  const colors = useBrowserColors();
  const insets = useSafeAreaInsets();
  const { width, height } = useWindowDimensions();
  const compact = size === "compact";
  const expandable = size === "expandable";
  const margin = Math.max(
    insets.left,
    insets.right,
    spacing.sm,
    (width - (compact ? 480 : 680)) / 2,
  );

  return (
    <Modal transparent statusBarTranslucent navigationBarTranslucent onRequestClose={onClose}>
      <GestureHandlerRootView
        style={{ flex: 1 }}
        accessibilityViewIsModal
        onAccessibilityEscape={onClose}
      >
        <BottomSheet
          detached
          topInset={insets.top}
          bottomInset={insets.bottom + spacing.sm}
          style={{ marginHorizontal: margin }}
          backgroundStyle={{ backgroundColor: colors.background, borderRadius: 22 }}
          handleIndicatorStyle={{ backgroundColor: colors.muted }}
          backdropComponent={Backdrop}
          enablePanDownToClose
          enableBlurKeyboardOnGesture
          keyboardBehavior="interactive"
          keyboardBlurBehavior="restore"
          android_keyboardInputMode="adjustResize"
          enableDynamicSizing={!expandable}
          snapPoints={expandable ? gitSnapPoints : undefined}
          maxDynamicContentSize={compact ? Math.min(480, height * 0.58) : height * 0.8}
          onClose={onClose}
        >
          {children}
        </BottomSheet>
      </GestureHandlerRootView>
    </Modal>
  );
}
