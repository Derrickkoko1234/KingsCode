import { describe, expect, it } from "vite-plus/test";

import { runDurationText, runSubjectLabel } from "./botActivity.logic";

describe("runSubjectLabel", () => {
  it("names a run nobody else woke", () => {
    expect(runSubjectLabel(null)).toBe("Manual");
  });

  it("names the trigger or chat event behind a run", () => {
    expect(runSubjectLabel("trigger:automation-1")).toBe("Trigger");
    expect(runSubjectLabel("thread:thread-1")).toBe("Chat event");
  });

  it("keeps a subject it does not recognize", () => {
    expect(runSubjectLabel("a friend asked")).toBe("a friend asked");
  });
});

describe("runDurationText", () => {
  it("is empty while a run is still going", () => {
    expect(runDurationText("2026-12-05T10:00:00.000Z", null)).toBeNull();
  });

  it("measures a finished run in hours, minutes, and seconds", () => {
    expect(runDurationText("2026-12-05T10:00:00.000Z", "2026-12-05T10:01:20.000Z")).toBe("1m 20s");
    expect(runDurationText("2026-12-05T10:00:00.000Z", "2026-12-05T11:02:03.000Z")).toBe(
      "1h 2m 3s",
    );
  });

  it("ignores timestamps that cannot be read or run backwards", () => {
    expect(runDurationText("not a date", "2026-12-05T10:00:00.000Z")).toBeNull();
    expect(runDurationText("2026-12-05T10:00:00.000Z", "2026-12-05T09:00:00.000Z")).toBeNull();
  });
});
