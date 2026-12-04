import { PullRequestDiffLoader } from "@t3tools/client-runtime/state/pull-requests";
import type { PreparedConnection } from "@t3tools/client-runtime/connection";
import type { PullRequestDiffInput } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  type KingsCodePullRequests,
  layerKingsCodePullRequestDiffLoader,
  setActiveKingsCodePullRequests,
} from "./kingsCodePullRequests";

const input = {
  projectId: "project-1",
  host: "github.com",
  repository: "acme/kingscode",
  number: 21,
} as unknown as PullRequestDiffInput;

// The gh loader never reads the HTTP connection.
const prepared = {} as PreparedConnection;

const loadWith = (input: PullRequestDiffInput) =>
  Effect.runPromiseExit(
    Effect.gen(function* () {
      const loader = yield* PullRequestDiffLoader.PullRequestDiffLoader;
      return yield* loader.load(prepared, input);
    }).pipe(Effect.provide(layerKingsCodePullRequestDiffLoader)),
  );

const controller = (loadDiff: KingsCodePullRequests["loadDiff"]) =>
  ({ loadDiff }) as unknown as KingsCodePullRequests;

afterEach(() => setActiveKingsCodePullRequests(null));

describe("layerKingsCodePullRequestDiffLoader", () => {
  it("reads the diff through the active gh controller", async () => {
    const seen: PullRequestDiffInput[] = [];
    setActiveKingsCodePullRequests(
      controller(async (request) => {
        seen.push(request);
        return { patch: "diff --git a/x b/x\n", truncated: false, nextCursor: null };
      }),
    );

    const exit = await loadWith(input);

    expect(exit._tag).toBe("Success");
    if (exit._tag === "Success") expect(exit.value.patch).toBe("diff --git a/x b/x\n");
    expect(seen).toEqual([input]);
  });

  it("fails with an environment error carrying gh's message", async () => {
    setActiveKingsCodePullRequests(
      controller(async () => {
        throw new Error("gh: Could not resolve to a PullRequest");
      }),
    );

    const exit = await loadWith(input);

    expect(exit._tag).toBe("Failure");
    expect(JSON.stringify(exit)).toContain("Could not resolve to a PullRequest");
    expect(JSON.stringify(exit)).toContain("EnvironmentInternalError");
  });

  it("fails while KingsCode is not connected", async () => {
    const exit = await loadWith(input);

    expect(exit._tag).toBe("Failure");
    expect(JSON.stringify(exit)).toContain("KingsCode is not connected.");
  });
});
