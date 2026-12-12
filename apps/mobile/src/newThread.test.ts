import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CommandId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type ModelSelection,
  type ServerProvider,
} from "@t3tools/contracts";
import { ATTACHMENT_ONLY_BOOTSTRAP_PROMPT } from "@t3tools/shared/composerContextReferences";

import {
  buildLaunchThreadInput,
  findReasoningOption,
  selectedOptionValue,
  withSelectedOption,
} from "./newThread.ts";

const launch = {
  commandId: CommandId.make("command"),
  threadId: ThreadId.make("thread"),
  messageId: MessageId.make("message"),
  projectId: ProjectId.make("project"),
  modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-6" },
  runtimeMode: "full-access",
} as const;

test("starts in the project checkout unless a worktree has a base branch", () => {
  const local = buildLaunchThreadInput({
    ...launch,
    text: "  Fix the login bug  ",
    envMode: "local",
    baseBranch: "main",
  });
  assert.deepEqual(local?.workspaceStrategy, { type: "root" });
  assert.equal(local?.creationSource, "mobile");
  assert.equal(local?.generateTitle, true);
  assert.equal(local?.title, "Fix the login bug");
  assert.deepEqual(local?.initialMessage, {
    messageId: launch.messageId,
    text: "Fix the login bug",
    attachments: [],
  });

  const worktree = buildLaunchThreadInput({
    ...launch,
    text: "Fix it",
    envMode: "worktree",
    baseBranch: "main",
  });
  assert.deepEqual(worktree?.workspaceStrategy, { type: "worktree", baseRef: "main" });

  const noBase = buildLaunchThreadInput({
    ...launch,
    text: "Fix it",
    envMode: "worktree",
    baseBranch: null,
  });
  assert.deepEqual(noBase?.workspaceStrategy, { type: "root" });
});

test("sends nothing for an empty message", () => {
  assert.equal(
    buildLaunchThreadInput({ ...launch, text: "  \n ", envMode: "local", baseBranch: null }),
    null,
  );
});

test("starts a thread with an attachment-only first message", () => {
  const attachment = {
    type: "file",
    id: "uploaded-notes",
    name: "notes.txt",
    mimeType: "text/plain",
    sizeBytes: 42,
  } as const;
  const input = buildLaunchThreadInput({
    ...launch,
    text: "",
    attachments: [attachment],
    envMode: "local",
    baseBranch: null,
  });
  assert.equal(input?.initialMessage?.text, ATTACHMENT_ONLY_BOOTSTRAP_PROMPT);
  assert.deepEqual(input?.initialMessage?.attachments, [attachment]);
  assert.equal(input?.initialMessage?.context?.records[0]?.kind, "file");
});

test("reads and changes a model's reasoning effort", () => {
  const provider = {
    models: [
      {
        slug: "gpt-6",
        name: "GPT-6",
        isCustom: false,
        capabilities: {
          optionDescriptors: [
            { id: "fast", label: "Fast", type: "boolean" },
            {
              id: "reasoningEffort",
              label: "Effort",
              type: "select",
              options: [
                { id: "low", label: "Low" },
                { id: "high", label: "High", isDefault: true },
              ],
            },
          ],
        },
      },
    ],
  } as unknown as Pick<ServerProvider, "models">;
  const descriptor = findReasoningOption(provider, "gpt-6");
  assert.equal(descriptor?.id, "reasoningEffort");
  assert.equal(findReasoningOption(provider, "other"), undefined);

  const selection: ModelSelection = {
    ...launch.modelSelection,
    options: [{ id: "fast", value: true }],
  };
  if (!descriptor) return;
  assert.equal(selectedOptionValue(selection, descriptor), "high");
  const changed = withSelectedOption(selection, descriptor.id, "low");
  assert.equal(selectedOptionValue(changed, descriptor), "low");
  assert.deepEqual(changed.options, [
    { id: "fast", value: true },
    { id: "reasoningEffort", value: "low" },
  ]);
});
