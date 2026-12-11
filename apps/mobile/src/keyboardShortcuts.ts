/** Maps keys reported by the native TextInput without treating plain Return as Send. */
export function textInputShortcut(key: string): "dismiss" | undefined {
  return key === "Escape" ? "dismiss" : undefined;
}
