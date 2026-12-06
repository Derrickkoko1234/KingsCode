import type { HostResourcesSnapshot } from "@t3tools/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { act, fakeTimers, render } from "../../../test/render";
import { SidebarMenu, SidebarProvider } from "../ui/sidebar";
import { SidebarResourceMeters, SidebarResourceMetersRestoreItem } from "./SidebarResourceMeters";
import { RESOURCE_METER_MODE_KEY, RESOURCE_METER_POLL_MS } from "./sidebarResourceMeters.logic";

const GIB = 1024 ** 3;
const GB = 1000 ** 3;

const state = vi.hoisted(() => ({
  data: null as HostResourcesSnapshot | null,
  error: null as string | null,
  refresh: vi.fn(),
  showMenu: vi.fn(),
}));

vi.mock("../../state/environments", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../state/environments")>()),
  usePrimaryEnvironmentId: () => "env-local",
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: () => ({ data: state.data, error: state.error, refresh: state.refresh }),
}));
vi.mock("../../localApi", () => ({
  readLocalApi: () => ({ contextMenu: { show: state.showMenu } }),
}));

function snapshot(overrides: Partial<HostResourcesSnapshot> = {}): HostResourcesSnapshot {
  return {
    sampledAt: 1,
    cpuUtilization: 0.18,
    cpuCount: 10,
    availableMemoryBytes: 32 * GIB - 21.4 * GIB,
    totalMemoryBytes: 32 * GIB,
    disk: { availableBytes: 256 * GB, totalBytes: 512 * GB },
    ...overrides,
  };
}

function Footer() {
  return (
    <SidebarProvider defaultOpen>
      <SidebarResourceMeters />
      <SidebarMenu>
        <SidebarResourceMetersRestoreItem />
      </SidebarMenu>
    </SidebarProvider>
  );
}

beforeEach(() => {
  localStorage.removeItem(RESOURCE_METER_MODE_KEY);
  state.data = snapshot();
  state.error = null;
  state.refresh.mockReset();
  state.showMenu.mockReset();
});

afterEach(() => {
  localStorage.removeItem(RESOURCE_METER_MODE_KEY);
});

describe("SidebarResourceMeters", () => {
  it("shows a bar and the used amount for CPU, memory and disk", async () => {
    await using screen = await render(<Footer />);
    const meters = screen.container.querySelectorAll('[role="meter"]');
    expect(meters).toHaveLength(3);
    expect(meters[0]?.getAttribute("aria-valuenow")).toBe("18");
    expect(meters[2]?.getAttribute("aria-valuenow")).toBe("50");
    const text = screen.container.textContent ?? "";
    expect(text).toContain("18%");
    expect(text).toContain("21.4/32 GB");
    expect(text).toContain("256/512 GB");
  });

  it("flags a resource that is running low with an icon, not only a color", async () => {
    state.data = snapshot({ disk: { availableBytes: 5 * GB, totalBytes: 512 * GB } });
    await using screen = await render(<Footer />);
    expect(screen.container.querySelectorAll("svg.lucide-triangle-alert")).toHaveLength(1);
  });

  it("toggles between detailed and compact with its button", async () => {
    await using screen = await render(<Footer />);
    await screen.getByRole("button", { name: "Show compact" }).click();
    const group = screen.container.querySelector("[data-resource-meters]");
    expect(group?.getAttribute("data-resource-meters")).toBe("compact");
    expect(group?.textContent).toContain("21/32G");
    expect(localStorage.getItem(RESOURCE_METER_MODE_KEY)).toBe('"compact"');

    await screen.getByRole("button", { name: "Show details" }).click();
    expect(group?.getAttribute("data-resource-meters")).toBe("detailed");
  });

  it("hides from the right-click menu and comes back from the footer button", async () => {
    state.showMenu.mockResolvedValue("hide");
    await using screen = await render(<Footer />);
    const group = screen.container.querySelector("[data-resource-meters]");
    expect(group).not.toBeNull();
    await act(() => {
      group?.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 4, clientY: 8 }),
      );
    });
    expect(state.showMenu).toHaveBeenCalledWith(
      expect.arrayContaining([
        expect.objectContaining({ id: "detailed", checked: true }),
        expect.objectContaining({ id: "hide" }),
      ]),
      { x: 4, y: 8 },
      "mouse",
    );
    await vi.waitFor(() =>
      expect(screen.container.querySelector("[data-resource-meters]")).toBeNull(),
    );

    await screen.getByRole("button", { name: "Show system resources" }).click();
    expect(screen.container.querySelector("[data-resource-meters]")).not.toBeNull();
  });

  it("asks for a new sample on an interval", async () => {
    using _timers = fakeTimers();
    await using _screen = await render(<Footer />);
    await act(() => vi.advanceTimersByTime(RESOURCE_METER_POLL_MS * 2));
    expect(state.refresh).toHaveBeenCalledTimes(2);
  });

  it("renders nothing when the machine cannot report resources", async () => {
    state.data = null;
    state.error = "Host resource monitoring isn't available.";
    await using screen = await render(<Footer />);
    expect(screen.container.querySelector("[data-resource-meters]")).toBeNull();
  });
});
