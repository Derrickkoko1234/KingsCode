import { ProviderDriverKind } from "@t3tools/contracts";
import { defineProviderClient } from "@t3tools/provider-core/client";

import { SubqSettings } from "./settings.ts";

export const subqClient = defineProviderClient({
  driverKind: ProviderDriverKind.make("subq"),
  label: "SubQ",
  featured: false,
  badgeLabel: "Preview",
  settingsSchema: SubqSettings,
  // The five-square symbol from https://console.subq.ai/logos/subq_symbol.svg, on a 3x3 grid.
  icon: {
    viewBox: "0 0 151.4796 151.4796",
    fill: { light: "#0834bc", dark: "#0834bc" },
    paths: [
      { d: "M0 0H50.493081V50.493081H0Z", fill: { light: "#ffe237", dark: "#ffe237" } },
      {
        d: "M50.493081 50.493081H100.986162V100.986162H50.493081Z",
        fill: { light: "#888888", dark: "#888888" },
      },
      {
        d: "M100.986162 0H151.479243V50.493081H100.986162Z",
        fill: { light: "#0834bc", dark: "#0834bc" },
      },
      {
        d: "M100.986162 100.986162H151.479243V151.479243H100.986162Z",
        fill: { light: "#3f7d31", dark: "#3f7d31" },
      },
      {
        d: "M0 100.986162H50.493081V151.479243H0Z",
        fill: { light: "#eb521e", dark: "#eb521e" },
      },
    ],
  },
  environmentFields: [
    {
      name: "SUBQ_API_KEY",
      label: "SubQ API key",
      description: "Required. Create one at console.subq.ai/api-keys.",
      placeholder: "Paste API key",
      sensitive: true,
    },
    {
      name: "SUBQ_BASE_URL",
      label: "API base URL",
      description: "Optional. Defaults to https://api.subq.ai/v1.",
      placeholder: "https://api.subq.ai/v1",
    },
  ],
});
