/**
 * Bounded tool-output truncation enforcing both line and UTF-8 byte caps so a
 * single 50k-line or mega-line tool output cannot stall WKWebView rendering.
 */

export const DEFAULT_TOOL_OUTPUT_MAX_LINES = 200;
export const DEFAULT_TOOL_OUTPUT_MAX_BYTES = 16 * 1024;

const UTF8_ENCODER = new TextEncoder();
const UTF8_DECODER = new TextDecoder("utf-8", { fatal: false });

export interface TruncatedToolOutput {
  readonly text: string;
  readonly truncated: boolean;
  readonly totalLines: number;
  readonly totalBytes: number;
}

/**
 * Truncates `input` when it exceeds `maxLines` (default 200) OR `maxBytes`
 * (default 16 KB UTF-8), appending a concise notice when clipped.
 */
export function truncateToolOutput(
  input: string,
  maxLines: number = DEFAULT_TOOL_OUTPUT_MAX_LINES,
  maxBytes: number = DEFAULT_TOOL_OUTPUT_MAX_BYTES,
): TruncatedToolOutput {
  const lines = input.split(/\r?\n/);
  const totalLines = lines.length;
  const totalBytes = UTF8_ENCODER.encode(input).byteLength;

  let clippedText = input;
  let wasTruncated = false;

  if (totalLines > maxLines) {
    clippedText = lines.slice(0, maxLines).join("\n");
    wasTruncated = true;
  }

  const clippedBytes = UTF8_ENCODER.encode(clippedText);
  if (clippedBytes.byteLength > maxBytes) {
    clippedText = UTF8_DECODER.decode(clippedBytes.slice(0, maxBytes));
    wasTruncated = true;
  }

  if (!wasTruncated) {
    return {
      text: input,
      truncated: false,
      totalLines,
      totalBytes,
    };
  }

  return {
    text: `${clippedText}\n\n… [output truncated: ${totalLines} lines, ${totalBytes} bytes; showing first ${maxLines} lines / ${maxBytes} bytes]`,
    truncated: true,
    totalLines,
    totalBytes,
  };
}
