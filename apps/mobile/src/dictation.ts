// Dictation only contributes text to a draft. It never initiates a send.
export function appendDictation(draft: string, transcript: string): string {
  const text = transcript.trim();
  if (!text) return draft;
  return draft + (draft && !/\s$/u.test(draft) ? " " : "") + text;
}

export function dictationError(code: string): string {
  switch (code) {
    case "not-allowed":
      return "Check microphone access and the offline language pack in device settings.";
    case "language-not-supported":
    case "network":
    case "service-not-allowed":
      return "On-device dictation is unavailable for this language. Check your offline language packs.";
    case "no-speech":
    case "speech-timeout":
      return "No speech detected. Try again.";
    default:
      return "Dictation stopped. Try again or type your message.";
  }
}
