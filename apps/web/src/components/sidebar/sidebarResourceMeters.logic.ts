import * as Schema from "effect/Schema";

export const RESOURCE_METER_MODE_KEY = "kingscode:sidebar:resource-meters";

export const ResourceMeterMode = Schema.Literals(["detailed", "compact", "hidden"]);
export type ResourceMeterMode = typeof ResourceMeterMode.Type;

/** The mode the toggle button switches to. A hidden block is restored to detailed. */
export function toggledResourceMeterMode(mode: ResourceMeterMode): ResourceMeterMode {
  return mode === "detailed" ? "compact" : "detailed";
}
