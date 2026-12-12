import { describe, expect, it } from "vite-plus/test";
import type { OrchestrationMessageContext } from "@t3tools/contracts";
import { appendSkillLocations, mapAgentSkill } from "./kingsCodeAdapter.ts";

describe("KingsCode skills", () => {
  it("maps SKILL.md frontmatter to provider skills", () => {
    expect(
      mapAgentSkill({
        name: "deploy",
        description: " Ship it ",
        path: "/home/u/.claude/skills/deploy/SKILL.md",
        scope: "user",
        disableModelInvocation: true,
        userInvocable: true,
      }),
    ).toEqual({
      name: "deploy",
      description: "Ship it",
      path: "/home/u/.claude/skills/deploy/SKILL.md",
      scope: "user",
      enabled: true,
      userInvocationOnly: true,
    });
  });

  it("tells the agent where picked skills are defined", () => {
    const context = {
      records: [
        { version: 1, contextId: "ctx_s", kind: "skill", label: "$pdf", name: "pdf" },
        { version: 1, contextId: "ctx_t", kind: "skill", label: "$x", name: "unknown" },
      ],
    } as unknown as OrchestrationMessageContext;
    const text = appendSkillLocations("Use it", context, new Map([["pdf", "/s/pdf/SKILL.md"]]));
    expect(text).toBe(
      'Use it\n\n- Skill "pdf" is defined in /s/pdf/SKILL.md. Read it and follow it.',
    );
    expect(appendSkillLocations("Plain", undefined, new Map())).toBe("Plain");
  });
});
