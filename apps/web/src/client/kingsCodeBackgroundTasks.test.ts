import { describe, expect, it } from "vite-plus/test";

import { pendingBackgroundTasksFromAgent } from "./kingsCodeBackgroundTasks";

describe("pendingBackgroundTasksFromAgent", () => {
  it("maps Claude Code task types to pending work kinds and links the starting tool call", () => {
    expect(
      pendingBackgroundTasksFromAgent([
        {
          taskId: "bnh08klrp",
          taskType: "local_bash",
          description: "Sleep 8 seconds in background",
          callId: "toolu_015s",
        },
        {
          taskId: "agent-1",
          taskType: "local_agent",
          description: "Find the parser",
          parentTaskId: "agent-0",
        },
        { taskId: "watch-1", taskType: "monitor", description: "Watch CI" },
        { taskId: "wf-1", taskType: "local_workflow", description: "  " },
      ]),
    ).toEqual([
      {
        taskId: "bnh08klrp",
        kind: "command",
        description: "Sleep 8 seconds in background",
        itemId: "item-tool-toolu_015s",
        nativeItemId: "toolu_015s",
      },
      {
        taskId: "agent-1",
        kind: "subagent",
        description: "Find the parser",
        parentTaskId: "agent-0",
      },
      { taskId: "watch-1", kind: "monitor", description: "Watch CI" },
      { taskId: "wf-1", kind: "background_task" },
    ]);
  });

  it("is empty when the agent reports nothing running", () => {
    expect(pendingBackgroundTasksFromAgent(undefined)).toEqual([]);
    expect(pendingBackgroundTasksFromAgent([])).toEqual([]);
    expect(
      pendingBackgroundTasksFromAgent([{ taskId: " ", taskType: "local_bash", description: "x" }]),
    ).toEqual([]);
  });
});
