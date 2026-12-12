import { memo } from "react";
import { Text, useColorScheme } from "react-native";

import { getSyntaxSpans } from "./syntax.ts";

const dark = { keyword: "#d9b5ff", string: "#8ce3de", literal: "#ffc88c", comment: "#b5becd" };
const light = { keyword: "#7525a5", string: "#006362", literal: "#944400", comment: "#505e70" };

/** Keeps selection and typography on the enclosing native Text, including uncolored gaps. */
export const SyntaxText = memo(function SyntaxText({
  text,
  hint,
  isFence,
}: {
  readonly text: string;
  readonly hint: string;
  readonly isFence?: boolean;
}) {
  const palette = useColorScheme() === "dark" ? dark : light;
  const spans = getSyntaxSpans(text, hint, isFence);
  if (!spans.length) return text;
  const parts = [];
  let offset = 0;
  for (const { start, end, kind } of spans) {
    if (start > offset) parts.push(text.slice(offset, start));
    parts.push(
      <Text key={start} style={{ color: palette[kind] }}>
        {text.slice(start, end)}
      </Text>,
    );
    offset = end;
  }
  parts.push(text.slice(offset));
  return <>{parts}</>;
});
