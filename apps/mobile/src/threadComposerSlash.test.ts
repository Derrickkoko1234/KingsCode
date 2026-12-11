import assert from "node:assert/strict";
import { test } from "node:test";
import { ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@t3tools/contracts";
import {
  applyComposerSlashItem,
  findComposerSlashItems,
  leadingSlashTrigger,
} from "./threadComposerSlash.ts";

const cwd = "/repositories/kingscode";
const checkedAt = "2026-12-11T07:00:00.000Z";
const provider: ServerProvider = {
  instanceId: ProviderInstanceId.make("codex"),
  driver: ProviderDriverKind.make("codex"),
  enabled: true,
  installed: true,
  version: null,
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt,
  models: [],
  slashCommands: [{ name: "status" }],
  skills: [],
  workspaceSnapshots: [
    {
      cwd,
      checkedAt,
      slashCommands: [{ name: "compact" }, { name: "review" }, { name: "diff" }],
      skills: [
        {
          name: "review",
          path: "/skills/review/SKILL.md",
          enabled: true,
          description: "Audit a patch",
        },
        {
          name: "private-review",
          path: "/skills/private/SKILL.md",
          enabled: true,
          userInvocable: false,
        },
        { name: "disabled", path: "/skills/disabled/SKILL.md", enabled: false },
      ],
    },
  ],
};

test("prefers the workspace catalog, dedupes commands and ranks workspace skills", () => {
  const input = { provider, cwd, showSkills: true, canCompact: false, query: "" };
  assert.deepEqual(
    findComposerSlashItems(input).map(({ label }) => label),
    ["/model", "/diff", "/skill:review"],
  );
  assert.deepEqual(
    findComposerSlashItems({ ...input, query: "audit" }).map(({ label }) => label),
    ["/skill:review"],
  );
  assert.deepEqual(
    findComposerSlashItems({ ...input, cwd: "/other" }).map(({ label }) => label),
    ["/model", "/status"],
  );
  assert.deepEqual(
    findComposerSlashItems({ ...input, showSkills: false, canCompact: true }).map(
      ({ label }) => label,
    ),
    ["/model", "/compact", "/review", "/diff"],
  );
});

test("replaces only the leading query, retaining arguments and web's skill syntax", () => {
  assert.equal(leadingSlashTrigger("Show /diff"), null);
  assert.equal(leadingSlashTrigger("/src/package.json"), null);
  assert.equal(leadingSlashTrigger("/skill:rev patch")?.query, "skill:rev");
  const input = { provider, cwd, showSkills: true, canCompact: false, query: "" };
  const [model, command, skill] = findComposerSlashItems(input);
  assert.ok(model && command && skill);
  assert.deepEqual(applyComposerSlashItem("/skill:rev patch", skill), {
    text: "$review patch",
    cursor: 8,
  });
  assert.deepEqual(applyComposerSlashItem("patch", command), { text: "/diff patch", cursor: 6 });
  assert.equal(applyComposerSlashItem("/mod", model).text, "");
});
