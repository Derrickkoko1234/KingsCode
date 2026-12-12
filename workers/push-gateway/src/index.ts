// Public Worker entry point. Only verified requests reach private Durable Object storage.

import {
  canonicalOrigin,
  LIVE_ACTIVITY_PATH,
  PUSH_PATH,
  pushResponse,
  verifyDelivery,
} from "./contract.ts";
import type { ProviderEnv } from "./providers.ts";

/** Worker bindings and the trusted public origin used in signatures. */
export interface Env extends ProviderEnv {
  GATEWAY_ORIGIN: string;
  PUSH_SENDERS: DurableObjectNamespace;
}

export { PushSender } from "./replay.ts";

export default {
  async fetch(request, env, ctx): Promise<Response> {
    const url = new URL(request.url);
    const path = url.pathname;
    if (
      url.protocol !== "https:" ||
      (path !== PUSH_PATH && path !== LIVE_ACTIVITY_PATH) ||
      /[?#]/.test(request.url)
    ) {
      return pushResponse(404);
    }
    if (request.method !== "POST") {
      return new Response(null, { status: 405, headers: { Allow: "POST" } });
    }
    try {
      const origin = canonicalOrigin(env.GATEWAY_ORIGIN);
      const verified = await verifyDelivery(request, origin, path);
      if (typeof verified === "number") return pushResponse(verified);
      const { publicKey, ...delivery } = verified;
      const result = env.PUSH_SENDERS.getByName(publicKey).fetch("https://push-sender.invalid/", {
        method: "POST",
        body: JSON.stringify(delivery),
      });
      // The provider outcome can still be recorded if the daemon disconnects first.
      ctx.waitUntil(
        result.then(
          () => undefined,
          () => undefined,
        ),
      );
      return await result;
    } catch {
      console.warn("push_gateway_unavailable");
      return pushResponse(503);
    }
  },
} satisfies ExportedHandler<Env>;
