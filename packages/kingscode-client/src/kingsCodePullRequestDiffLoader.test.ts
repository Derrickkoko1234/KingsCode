import { PullRequestDiffLoader } from "@t3tools/client-runtime/state/pull-requests";
import type { PreparedConnection } from "@t3tools/client-runtime/connection";
import { EnvironmentId, type PullRequestDiffInput } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  type KingsCodePullRequests,
  layerKingsCodePullRequestDiffLoader,
  setActiveKingsCodePullRequests,
} from "./kingsCodePullRequests.ts";

const input = {
  projectId: "project-1",
  host: "github.com",
  repository: "acme/kingscode",
  number: 21,
} as unknown as PullRequestDiffInput;

const ENV_A = EnvironmentId.make("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa");
const ENV_B = EnvironmentId.make("bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb");

const prepared = { environmentId: ENV_A } as PreparedConnection;

const loadWith = (input: PullRequestDiffInput, connection: PreparedConnection = prepared) =>
  Effect.runPromiseExit(
    Effect.gen(function* () {
      const loader = yield* PullRequestDiffLoader.PullRequestDiffLoader;
      return yield* loader.load(connection, input);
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
      ENV_A,
    );

    const exit = await loadWith(input);

    expect(exit._tag).toBe("Success");
    if (exit._tag === "Success") expect(exit.value.patch).toBe("diff --git a/x b/x\n");
    expect(seen).toEqual([input]);
  });

  it("routes pull request diff requests to the controller matching prepared.environmentId", async () => {
    setActiveKingsCodePullRequests(
      controller(async () => ({ patch: "patch-a", truncated: false, nextCursor: null })),
      ENV_A,
    );
    setActiveKingsCodePullRequests(
      controller(async () => ({ patch: "patch-b", truncated: false, nextCursor: null })),
      ENV_B,
    );

    const exitA = await loadWith(input, { environmentId: ENV_A } as PreparedConnection);
    const exitB = await loadWith(input, { environmentId: ENV_B } as PreparedConnection);

    expect(exitA._tag === "Success" && exitA.value.patch).toBe("patch-a");
    expect(exitB._tag === "Success" && exitB.value.patch).toBe("patch-b");
  });

  it("fails with an environment error carrying gh's message", async () => {
    setActiveKingsCodePullRequests(
      controller(async () => {
        throw new Error("gh: Could not resolve to a PullRequest");
      }),
      ENV_A,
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
