import assert from "node:assert/strict";
import { test } from "node:test";
import type { HostResourcesSnapshot } from "@t3tools/contracts";
import { resourceMeters } from "@t3tools/shared/hostResourceMeters";

const GIB = 1024 ** 3;
const GB = 1000 ** 3;
const snapshot: HostResourcesSnapshot = {
  sampledAt: 1,
  cpuUtilization: 0.8,
  cpuCount: 12,
  availableMemoryBytes: 3 * GIB,
  totalMemoryBytes: 32 * GIB,
  disk: { availableBytes: 9 * GB, totalBytes: 128 * GB },
};

test("uses web's CPU, RAM and disk pressure thresholds and compact labels", () => {
  const meters = resourceMeters(snapshot);
  assert.deepEqual(
    meters.map(({ level, compactValue }) => [level, compactValue]),
    [
      ["warning", "80%"],
      ["critical", "29/32G"],
      ["critical", "119/128G"],
    ],
  );
  assert.equal(resourceMeters({ ...snapshot, cpuUtilization: 0.9 })[0].level, "critical");
  assert.equal(resourceMeters({ ...snapshot, cpuUtilization: 0.79 })[0].level, "normal");
});

test("treats unsupported host measurements as missing instead of empty or full", () => {
  const { disk: _disk, ...older } = snapshot;
  const meters = resourceMeters({ ...older, cpuUtilization: null, totalMemoryBytes: 0 });
  assert.deepEqual(
    meters.map(({ compactValue, fraction }) => [compactValue, fraction]),
    [
      [null, null],
      [null, null],
      [null, null],
    ],
  );
});
