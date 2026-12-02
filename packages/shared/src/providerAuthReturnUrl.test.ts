import { describe, expect, it } from "vite-plus/test";
import { providerAuthReturnUrl } from "./providerAuthReturnUrl.ts";

describe("provider auth return destinations", () => {
  it("returns to the local app's Welcome and the selected settings instance", () => {
    expect(
      providerAuthReturnUrl("http://127.0.0.1:5733/welcome?code=secret#agents:machine-id"),
    ).toBe("http://127.0.0.1:5733/welcome#agents:machine-id");
    expect(
      providerAuthReturnUrl("http://localhost:5733/settings/providers?instanceId=work&code=secret"),
    ).toBe("http://localhost:5733/settings/providers?instanceId=work");
  });
  it.each([
    "t3code://app/welcome",
    "https://app.t3.codes/welcome",
    "http://127.0.0.1:5733/welcome/../evil",
    "https://attacker.example/welcome",
  ])("rejects %s", (url) => expect(providerAuthReturnUrl(url)).toBeUndefined());
});
