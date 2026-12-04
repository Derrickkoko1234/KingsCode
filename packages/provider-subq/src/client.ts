import { ProviderDriverKind } from "@t3tools/contracts";
import { defineProviderClient } from "@t3tools/provider-core/client";

import { SubqSettings } from "./settings.ts";

export const subqClient = defineProviderClient({
  driverKind: ProviderDriverKind.make("subq"),
  label: "SubQ",
  featured: false,
  badgeLabel: "Preview",
  settingsSchema: SubqSettings,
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
