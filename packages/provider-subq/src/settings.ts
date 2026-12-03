// Shared with the client settings form; keep schema code browser-safe.
import { CustomModelSetting, makeProviderSettingsSchema } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

/**
 * SubQ runs inside the KingsCode daemon, which calls SubQ's API directly, so there is no binary
 * or launch argument to configure. The API key is an environment field (see `client.ts`).
 */
export const SubqSettings = makeProviderSettingsSchema({
  // Off by default: it needs an API key before it can do anything.
  enabled: Schema.Boolean.pipe(
    Schema.withDecodingDefault(Effect.succeed(false)),
    Schema.annotateKey({ providerSettingsForm: { hidden: true } }),
  ),
  customModels: Schema.Array(CustomModelSetting).pipe(
    Schema.withDecodingDefault(Effect.succeed([])),
    Schema.annotateKey({ providerSettingsForm: { hidden: true } }),
  ),
});
export type SubqSettings = typeof SubqSettings.Type;
