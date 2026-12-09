import { stripClaudeAgentReportMarkup } from "@kingscode/client/kingsCodeToolPresentation";
import type { TrimmedNonEmptyString } from "@t3tools/contracts";
import { StyleSheet, Text, View } from "react-native";

// Exercise the shared runtime and type exports until this route has real content.
const appName: typeof TrimmedNonEmptyString.Type = stripClaudeAgentReportMarkup("KingsCode");

export default function HomeScreen() {
  return (
    <View style={styles.container}>
      <Text accessibilityRole="header">{appName}</Text>
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
  },
});
