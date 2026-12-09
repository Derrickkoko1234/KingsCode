import type { KingsCodePlatformHooks } from "./kingsCodePlatformHooks.ts";

export const testKingsCodePlatform: KingsCodePlatformHooks = {
  getDaemonClient: () => {
    throw new Error("This test must supply a daemon client override");
  },
  subscribeLifecycle: () => () => undefined,
  createSubscriptionId: () => crypto.randomUUID(),
};
