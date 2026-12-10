import assert from "node:assert/strict";
import { test } from "node:test";
import { parseElicitationForm } from "@kingscode/client/elicitationForm";
import {
  secretAnswerToDaemonParams,
  secretRequestItemId,
} from "@kingscode/client/kingsCodeAgentTools";
import {
  CommandId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
  type ProviderApprovalOption,
} from "@t3tools/contracts";
import { makeUnsafe } from "effect/DateTime";

import {
  approvalOptions,
  buildResponseCommand,
  buildSecretAnswer,
  questionAnswers,
  questionInput,
} from "./threadResponses.ts";

const threadId = ThreadId.make("thread");
const commandId = CommandId.make("command");
const requestId = RuntimeRequestId.make("request");

test("uses provider approval options with their labels, warnings, and decisions intact", () => {
  const approve = { decision: "accept", label: "Allow once" } as const;
  const rule = {
    decision: "acceptAlways",
    label: "Allow writes to build",
    warning: "Affects future runs",
  } as const;
  const deny = { decision: "decline", label: "Deny write" } as const;
  const options: readonly ProviderApprovalOption[] = [deny, rule, approve];
  assert.deepEqual(approvalOptions(options), [deny, approve, rule]);
  assert.deepEqual(approvalOptions([]), []);
  assert.deepEqual(
    approvalOptions(undefined).map(({ decision }) => decision),
    ["decline", "accept", "cancel", "acceptForSession"],
  );
  assert.deepEqual(buildResponseCommand(threadId, commandId, requestId, rule), {
    type: "runtime-request.respond",
    threadId,
    commandId,
    requestId,
    decision: "acceptAlways",
  });
});

test("maps parsed fields to native input types and round-trips web answer values", () => {
  const form = parseElicitationForm(
    {
      type: "object",
      properties: {
        note: { type: "string" },
        retries: { type: "integer" },
        ratio: { type: "number" },
        confirm: { type: "boolean" },
        flavor: { type: "string", oneOf: [{ const: " exact ", title: "Exact" }] },
        extras: { type: "array", items: { type: "string", enum: ["lint", "test"] } },
        optional: { type: "string", enum: ["on", "off"] },
      },
      required: ["retries", "confirm", "flavor"],
    },
    "Configure the run",
  );
  assert.ok(form);
  const inputs = form.questions.map(questionInput);
  assert.deepEqual(
    inputs.map(({ kind }) => kind),
    ["text", "integer", "number", "boolean", "choice", "multipleChoice", "choice"],
  );
  assert.deepEqual(
    inputs[3]?.options.map(({ label, value }) => [label, value]),
    [
      ["Yes", "true"],
      ["No", "false"],
    ],
  );
  assert.equal(inputs[4]?.options[0]?.value, " exact ");
  assert.equal(inputs[4]?.acceptsText, false);

  const drafts = {
    note: { customAnswer: " two lines\n of text " },
    retries: { customAnswer: "-3" },
    ratio: { customAnswer: "-0.5" },
    confirm: { selectedOptionValues: ["false"] },
    flavor: { selectedOptionValues: [" exact "] },
    extras: { selectedOptionValues: ["test", "lint"] },
  };
  const answers = questionAnswers(form.questions, drafts);
  assert.deepEqual(answers, {
    note: "two lines\n of text",
    retries: "-3",
    ratio: "-0.5",
    confirm: "false",
    flavor: " exact ",
    extras: ["test", "lint"],
  });
  assert.deepEqual(form.content(answers ?? {}), {
    note: "two lines\n of text",
    retries: -3,
    ratio: -0.5,
    confirm: false,
    flavor: " exact ",
    extras: ["test", "lint"],
  });
  assert.deepEqual(
    buildResponseCommand(threadId, commandId, requestId, { answers: answers ?? {} }),
    {
      type: "runtime-request.respond",
      threadId,
      commandId,
      requestId,
      answers,
    },
  );
  assert.equal(
    questionAnswers(form.questions, { ...drafts, retries: { customAnswer: "1.5" } }),
    null,
  );
  assert.equal(questionAnswers(form.questions, { ...drafts, retries: { customAnswer: "" } }), null);
});

test("uses the secret RPC payload for single and named fields or to decline", () => {
  const item = {
    id: TurnItemId.make(secretRequestItemId(requestId)),
    type: "secret_request",
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "running",
    title: null,
    startedAt: null,
    completedAt: null,
    updatedAt: makeUnsafe(0),
    secretStatus: "pending",
    label: "Credential",
    reason: "For testing",
  } as const;
  const single = buildSecretAnswer(item, { "": " example " });
  assert.deepEqual(single, {
    threadId,
    turnItemId: item.id,
    answer: { type: "save", secret: "example" },
  });
  assert.ok(single);
  assert.deepEqual(secretAnswerToDaemonParams(single), {
    threadId,
    requestId,
    action: "save",
    values: { "": "example" },
  });
  const named = {
    ...item,
    fields: [
      { name: "first", label: "First" },
      { name: "second", label: "Second" },
    ],
  };
  assert.deepEqual(
    buildSecretAnswer(named, { first: "one", second: "two", extra: "unused" })?.answer,
    { type: "save", values: { first: "one", second: "two" } },
  );
  assert.equal(buildSecretAnswer(named, { first: "one", second: " " }), null);
  assert.deepEqual(buildSecretAnswer(named)?.answer, { type: "decline" });
  assert.equal(buildSecretAnswer({ ...item, id: TurnItemId.make("unrecognized") }), null);
});
