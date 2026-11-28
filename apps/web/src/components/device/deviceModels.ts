import {
  resolveDeviceModelId,
  type DeviceAccessorySource,
  type DeviceModelSource,
} from "@t3tools/client-runtime/device/model";
import type { DevicePlatform } from "@t3tools/contracts";

// The device meshes come from Apple's AR assets, which carry no redistribution license, so they
// are not in the repository. A checkout without `./models/*.glb` builds and shows no device frame.
const modelUrlsByFile = import.meta.glob<string>("./models/*.glb", {
  query: "?url",
  import: "default",
  eager: true,
});

function modelUrl(fileName: string): string | undefined {
  return modelUrlsByFile[`./models/${fileName}`];
}

const models: Partial<Record<DeviceModelSource["id"], DeviceModelSource>> = {};
for (const id of ["iphone-duo", "iphone-18-pro", "iphone-18-pro-max", "ipad-pro-13-m5"] as const) {
  const url = modelUrl(`${id}.glb`);
  if (url !== undefined) models[id] = { id, url };
}

/** The 3D frame for a device, or null when the device is unknown or its model is not installed. */
export function deviceModel(platform: DevicePlatform, name: string): DeviceModelSource | null {
  const id = resolveDeviceModelId(platform, name);
  return id ? (models[id] ?? null) : null;
}

const keyboardUrl = modelUrl("ipad-pro-13-m5-magic-keyboard.glb");
const keyboard: DeviceAccessorySource | null =
  keyboardUrl === undefined
    ? null
    : { id: "ipad-pro-13-m5-magic-keyboard", modelId: "ipad-pro-13-m5", url: keyboardUrl };

/** The iPad keyboard accessory, or null when the device has none or its model is not installed. */
export function deviceKeyboard(
  platform: DevicePlatform,
  name: string,
): DeviceAccessorySource | null {
  return keyboard !== null && resolveDeviceModelId(platform, name) === keyboard.modelId
    ? keyboard
    : null;
}
