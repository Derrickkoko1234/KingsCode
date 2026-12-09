import * as NodeFileSystem from "@effect/platform-node/NodeFileSystem";
import * as NodePath from "@effect/platform-node/NodePath";
import { describe, expect, it } from "vite-plus/test";
import { ORCHESTRATION_V2_WS_METHODS, WS_METHODS, WsRpcGroup } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";
import * as Result from "effect/Result";
import * as RpcSchema from "effect/rpc/RpcSchema";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import {
  answerUnsupportedRpc,
  EMPTY_RPC_VALUES,
  IDLE_STREAM_RPC_METHODS,
  UNAVAILABLE_RPC_FEATURES,
  WIRED_RPC_METHODS,
} from "./kingsCodeUnsupported.ts";
import { KINGSCODE_PULL_REQUEST_METHODS } from "./kingsCodePullRequests.ts";
import { AUTOMATION_RPC_METHODS } from "./kingsCodeAutomation.ts";

const METHOD_NAMESPACES = { WS_METHODS, ORCHESTRATION_V2_WS_METHODS };
const ALL_METHODS: ReadonlyArray<string> = Object.values(METHOD_NAMESPACES).flatMap((methods) =>
  Object.values(methods),
);

/** The schema one value of the method must match: the stream item for a subscription. */
function valueSchema(method: string) {
  const rpc = WsRpcGroup.requests.get(method);
  if (rpc === undefined) throw new Error(`${method} has no RPC definition.`);
  const schema = RpcSchema.isStreamSchema(rpc.successSchema)
    ? rpc.successSchema.success
    : rpc.successSchema;
  return schema as Schema.Decoder<unknown>;
}

describe("KingsCode RPC classification", () => {
  it("puts every contract method in exactly one table", () => {
    // WIRED_RPC_METHODS already includes the automation methods.
    const tables = [
      WIRED_RPC_METHODS,
      EMPTY_RPC_VALUES,
      UNAVAILABLE_RPC_FEATURES,
      IDLE_STREAM_RPC_METHODS,
    ];
    const misclassified = ALL_METHODS.filter(
      (method) => tables.filter((table) => table.has(method)).length !== 1,
    );
    expect(misclassified).toEqual([]);
    // No table keeps a method the contracts dropped.
    expect(tables.reduce((total, table) => total + table.size, 0)).toBe(ALL_METHODS.length);
  });

  it("lists as wired exactly the methods the adapter handles", async () => {
    const source = await Effect.runPromise(
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const sourcePath = yield* path.fromFileUrl(
          new URL("./kingsCodeAdapter.ts", import.meta.url),
        );
        return yield* fs.readFileString(sourcePath);
      }).pipe(Effect.provide([NodeFileSystem.layer, NodePath.layer])),
    );
    const start = source.indexOf("const invokeRpcMethod");
    const body = source.slice(start, source.indexOf("const protocolClient", start));
    const handled = Array.from(
      body.matchAll(/(?:case |method === )(WS_METHODS|ORCHESTRATION_V2_WS_METHODS)\.(\w+)/g),
      ([, namespace, key]) =>
        (METHOD_NAMESPACES as Record<string, Record<string, string>>)[namespace!]![key!]!,
    );
    // Pull request and issue methods share one dispatch table instead of a `case` each.
    expect(body).toContain("KINGSCODE_PULL_REQUEST_METHODS.has(method)");
    // Scheduling and workflows dispatch by the method strings in kingsCodeAutomation.ts.
    expect(
      [...handled, ...KINGSCODE_PULL_REQUEST_METHODS, ...AUTOMATION_RPC_METHODS].toSorted(),
    ).toEqual([...WIRED_RPC_METHODS].toSorted());
  });

  it("only leaves streaming methods idle", () => {
    for (const method of IDLE_STREAM_RPC_METHODS) {
      const rpc = WsRpcGroup.requests.get(method)!;
      expect(RpcSchema.isStreamSchema(rpc.successSchema), method).toBe(true);
    }
  });

  it.each([...EMPTY_RPC_VALUES])("answers %s with a value its schema accepts", (method, value) => {
    expect(() => Schema.decodeUnknownSync(valueSchema(method))(value)).not.toThrow();
  });
});

describe("answerUnsupportedRpc", () => {
  const failureMessage = async (method: string) => {
    const answer = answerUnsupportedRpc(method);
    const effect = Stream.isStream(answer) ? Stream.runDrain(answer) : answer;
    const result = await Effect.runPromise(Effect.result(effect));
    if (Result.isSuccess(result)) throw new Error(`Expected ${method} to fail`);
    return result.failure.message;
  };

  it("fails actions with the feature's name, as an Effect or a Stream", async () => {
    await expect(failureMessage(WS_METHODS.projectsCreateFromThread)).resolves.toBe(
      "Creating a project from a thread isn't available in KingsCode yet.",
    );
    expect(Effect.isEffect(answerUnsupportedRpc(WS_METHODS.subscribeResourceTelemetry))).toBe(
      false,
    );
    await expect(failureMessage(WS_METHODS.subscribeResourceTelemetry)).resolves.toContain(
      "isn't available in KingsCode yet.",
    );
  });

  it("never reports success for a method it does not know", async () => {
    await expect(failureMessage("future.method")).resolves.toBe(
      "future.method isn't available in KingsCode yet.",
    );
  });

  it("sends a subscription's empty item and stays open", async () => {
    const answer = answerUnsupportedRpc(WS_METHODS.subscribeDeviceState) as Stream.Stream<
      unknown,
      Error
    >;
    const outcome = await Effect.runPromise(
      Stream.runCollect(Stream.take(answer, 2)).pipe(Effect.timeoutOption("20 millis")),
    );
    expect(outcome._tag).toBe("None");
    await expect(Effect.runPromise(Stream.runCollect(Stream.take(answer, 1)))).resolves.toEqual([
      {
        hosts: [],
        hostStatus: "disabled",
        hostStatuses: {},
        devices: [],
        sessions: [],
        onboardingCompleted: false,
        agentAccessEnabled: false,
        hubBasePath: "/api/device-hub",
        revision: 0,
      },
    ]);
  });
});
