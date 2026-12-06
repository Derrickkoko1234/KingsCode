import type { HostResourcesSnapshot } from "@t3tools/contracts";
import * as Schema from "effect/Schema";

export const RESOURCE_METER_MODE_KEY = "kingscode:sidebar:resource-meters";

export const ResourceMeterMode = Schema.Literals(["detailed", "compact", "hidden"]);
export type ResourceMeterMode = typeof ResourceMeterMode.Type;

/** How often the meters ask for a new sample while the window is visible. */
export const RESOURCE_METER_POLL_MS = 3_000;

export type ResourceMeterKind = "cpu" | "memory" | "disk";
export type ResourceMeterLevel = "normal" | "warning" | "critical";

export interface ResourceMeter {
  readonly kind: ResourceMeterKind;
  /** Share in use, from 0 to 1; null while unknown. */
  readonly fraction: number | null;
  readonly level: ResourceMeterLevel;
  /** Text beside the bar, e.g. "18%" or "21.4/32 GB". */
  readonly value: string | null;
  /** The compact row's text, e.g. "18%" or "21/32G". */
  readonly compactValue: string | null;
  readonly usedBytes: number | null;
  readonly availableBytes: number | null;
  readonly totalBytes: number | null;
}

const GIB = 1024 ** 3;
const GB = 1000 ** 3;
const TB = 1000 ** 4;

// CPU and memory share one scale: sustained use at these levels slows everything down.
const LOAD_WARNING = 0.8;
const LOAD_CRITICAL = 0.9;
// A disk is in trouble when little space is left, whatever its size.
const DISK_WARNING_FREE_FRACTION = 0.1;
const DISK_CRITICAL_FREE_FRACTION = 0.05;
const DISK_WARNING_FREE_BYTES = 20 * GB;
const DISK_CRITICAL_FREE_BYTES = 10 * GB;

function clampFraction(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function loadLevel(fraction: number | null): ResourceMeterLevel {
  if (fraction === null) return "normal";
  if (fraction >= LOAD_CRITICAL) return "critical";
  if (fraction >= LOAD_WARNING) return "warning";
  return "normal";
}

export function diskLevel(availableBytes: number, totalBytes: number): ResourceMeterLevel {
  if (totalBytes <= 0) return "normal";
  const freeFraction = availableBytes / totalBytes;
  if (availableBytes < DISK_CRITICAL_FREE_BYTES || freeFraction < DISK_CRITICAL_FREE_FRACTION) {
    return "critical";
  }
  if (availableBytes < DISK_WARNING_FREE_BYTES || freeFraction < DISK_WARNING_FREE_FRACTION) {
    return "warning";
  }
  return "normal";
}

/** Drops a trailing ".0" so whole numbers read as "32", not "32.0". */
function trimmed(value: number, digits: number): string {
  return value.toFixed(digits).replace(/\.0+$/, "");
}

interface ByteUnit {
  readonly divisor: number;
  readonly label: string;
  readonly short: string;
}

/** Memory follows Activity Monitor (binary units); disks follow Finder (decimal units). */
function byteUnit(kind: "memory" | "disk", totalBytes: number): ByteUnit {
  if (kind === "memory") return { divisor: GIB, label: "GB", short: "G" };
  return totalBytes >= TB
    ? { divisor: TB, label: "TB", short: "T" }
    : { divisor: GB, label: "GB", short: "G" };
}

export function formatUsedOfTotal(
  kind: "memory" | "disk",
  usedBytes: number,
  totalBytes: number,
): { readonly value: string; readonly compactValue: string } {
  const unit = byteUnit(kind, totalBytes);
  const used = usedBytes / unit.divisor;
  const total = totalBytes / unit.divisor;
  // Terabytes need a decimal to move at all; whole gigabytes are precise enough for disks.
  const usedDigits = unit.divisor === TB || (kind === "memory" && used < 100) ? 1 : 0;
  const totalDigits = unit.divisor === TB ? 1 : 0;
  return {
    value: `${trimmed(used, usedDigits)}/${trimmed(total, totalDigits)} ${unit.label}`,
    compactValue: `${trimmed(used, unit.divisor === TB ? 1 : 0)}/${trimmed(total, totalDigits)}${unit.short}`,
  };
}

/** Formats a byte count on its own, for tooltips. */
export function formatBytes(kind: "memory" | "disk", bytes: number): string {
  const unit = byteUnit(kind, bytes);
  const amount = bytes / unit.divisor;
  return `${trimmed(amount, amount < 100 ? 1 : 0)} ${unit.label}`;
}

function emptyMeter(kind: ResourceMeterKind): ResourceMeter {
  return {
    kind,
    fraction: null,
    level: "normal",
    value: null,
    compactValue: null,
    usedBytes: null,
    availableBytes: null,
    totalBytes: null,
  };
}

function cpuMeter(snapshot: HostResourcesSnapshot | null): ResourceMeter {
  if (snapshot === null || snapshot.cpuUtilization === null) return emptyMeter("cpu");
  const fraction = clampFraction(snapshot.cpuUtilization);
  const percent = `${Math.round(fraction * 100)}%`;
  return {
    ...emptyMeter("cpu"),
    fraction,
    level: loadLevel(fraction),
    value: percent,
    compactValue: percent,
  };
}

function bytesMeter(
  kind: "memory" | "disk",
  availableBytes: number,
  totalBytes: number,
): ResourceMeter {
  if (totalBytes <= 0) return emptyMeter(kind);
  const available = Math.min(Math.max(0, availableBytes), totalBytes);
  const used = totalBytes - available;
  const fraction = clampFraction(used / totalBytes);
  return {
    kind,
    fraction,
    level: kind === "disk" ? diskLevel(available, totalBytes) : loadLevel(fraction),
    ...formatUsedOfTotal(kind, used, totalBytes),
    usedBytes: used,
    availableBytes: available,
    totalBytes,
  };
}

export function resourceMeters(
  snapshot: HostResourcesSnapshot | null,
): readonly [ResourceMeter, ResourceMeter, ResourceMeter] {
  const disk = snapshot?.disk ?? null;
  return [
    cpuMeter(snapshot),
    snapshot === null
      ? emptyMeter("memory")
      : bytesMeter("memory", snapshot.availableMemoryBytes, snapshot.totalMemoryBytes),
    disk === null ? emptyMeter("disk") : bytesMeter("disk", disk.availableBytes, disk.totalBytes),
  ];
}

/** The mode the toggle button switches to. A hidden block is restored to detailed. */
export function toggledResourceMeterMode(mode: ResourceMeterMode): ResourceMeterMode {
  return mode === "detailed" ? "compact" : "detailed";
}
