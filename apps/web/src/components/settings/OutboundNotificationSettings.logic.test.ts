import { describe, expect, it } from "vite-plus/test";

import { isOutboundNotificationUrl } from "./OutboundNotificationSettings.logic";

describe("outbound notification destinations", () => {
  it("allows empty destinations to turn delivery off", () => {
    expect(isOutboundNotificationUrl("", "gateway")).toBe(true);
    expect(isOutboundNotificationUrl("", "webhook")).toBe(true);
  });

  it.each(["https://gateway.example", "https://gateway.example/", "https://gateway.example:8443"])(
    "allows the HTTPS gateway origin %s",
    (url) => {
      expect(isOutboundNotificationUrl(url, "gateway")).toBe(true);
    },
  );

  it.each([
    "http://gateway.example",
    "https://gateway.example/v1/push",
    "https://gateway.example/?token=value",
    "https://gateway.example?",
  ])("rejects the gateway URL %s", (url) => {
    expect(isOutboundNotificationUrl(url, "gateway")).toBe(false);
  });

  it.each(["https://ntfy.sh/alerts", "http://ntfy.example:8080/alerts?key=value"])(
    "allows the ntfy destination %s",
    (url) => {
      expect(isOutboundNotificationUrl(url, "webhook")).toBe(true);
    },
  );

  it.each([
    "ftp://example.com",
    "https://user:secret@example.com",
    "https://@example.com",
    "https://example.com#",
    "https://example.com#fragment",
    "https:///example.com",
    "https://bad host",
    "example.com",
  ])("rejects the destination %s for either channel", (url) => {
    expect(isOutboundNotificationUrl(url, "gateway")).toBe(false);
    expect(isOutboundNotificationUrl(url, "webhook")).toBe(false);
  });
});
