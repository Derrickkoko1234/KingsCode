// The translation code formats shared auth errors using the browser's byte-string API.
import { Base64 } from "effect/encoding";

globalThis.btoa ??= (value) =>
  Base64.encode(
    Uint8Array.from(value, (character) => {
      const byte = character.charCodeAt(0);
      if (byte > 255) throw new DOMException("Expected a byte string.", "InvalidCharacterError");
      return byte;
    }),
  );

globalThis.atob ??= (value) => {
  let encoded = value.replace(/[\t\n\f\r ]/g, "");
  if (!encoded.includes("=") && encoded.length % 4 > 1) {
    encoded = encoded.padEnd(Math.ceil(encoded.length / 4) * 4, "=");
  }
  const decoded = Base64.decode(encoded);
  if (decoded._tag === "Failure") {
    throw new DOMException("Invalid Base64 input.", "InvalidCharacterError");
  }
  let binary = "";
  for (const byte of decoded.success) binary += String.fromCharCode(byte);
  return binary;
};
