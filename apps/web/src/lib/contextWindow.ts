export function formatContextWindowTokens(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "0";
  }
  if (value < 1_000) {
    return `${Math.round(value)}`;
  }
  if (value < 10_000) {
    return `${(value / 1_000).toFixed(1).replace(/\.0$/, "")}k`;
  }
  if (value < 999_500) {
    return `${Math.round(value / 1_000)}k`;
  }
  return `${(value / 1_000_000).toFixed(1).replace(/\.0$/, "")}m`;
}

/**
 * Like {@link formatContextWindowTokens}, but keeps one decimal at every scale (`497.1k`, not
 * `497k`), so rows that add up to the window still read as adding up.
 */
export function formatContextWindowTokensPrecise(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "0";
  }
  if (value < 1_000) {
    return `${Math.round(value)}`;
  }
  const oneDecimal = (scaled: number) => scaled.toFixed(1).replace(/\.0$/, "");
  // Past 999.95k one decimal would read 1000k, so it moves to millions.
  if (value < 999_950) {
    return `${oneDecimal(value / 1_000)}k`;
  }
  return `${oneDecimal(value / 1_000_000)}m`;
}
