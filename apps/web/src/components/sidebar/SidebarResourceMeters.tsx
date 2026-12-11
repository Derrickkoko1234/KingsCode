import type { ContextMenuItem, ContextMenuSource, EnvironmentId } from "@t3tools/contracts";
import {
  ChevronsDownUpIcon,
  ChevronsUpDownIcon,
  CpuIcon,
  GaugeIcon,
  HardDriveIcon,
  MemoryStickIcon,
  TriangleAlertIcon,
  type LucideIcon,
} from "lucide-react";
import { useGT } from "gt-react";
import { memo, useEffect, useEffectEvent, type MouseEvent, type ReactNode } from "react";

import { settlePromise } from "@t3tools/client-runtime/state/runtime";
import { contextMenuSourceOf, openContextMenuFromKeyboard } from "../../contextMenuSource";
import { useLocalStorage } from "../../hooks/useLocalStorage";
import { getDocumentActivity, subscribeDocumentReturn } from "../../lib/documentActivity";
import { cn } from "../../lib/utils";
import { readLocalApi } from "../../localApi";
import { usePrimaryEnvironmentId } from "../../state/environments";
import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { Button } from "../ui/button";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { SidebarMenuButton, SidebarMenuItem } from "../ui/sidebar";
import {
  formatBytes,
  RESOURCE_METER_POLL_MS,
  resourceMeters,
  type ResourceMeter,
  type ResourceMeterKind,
  type ResourceMeterLevel,
} from "@t3tools/shared/hostResourceMeters";
import {
  RESOURCE_METER_MODE_KEY,
  ResourceMeterMode,
  toggledResourceMeterMode,
} from "./sidebarResourceMeters.logic";

export function useResourceMeterMode() {
  return useLocalStorage<ResourceMeterMode, ResourceMeterMode>(
    RESOURCE_METER_MODE_KEY,
    "detailed",
    ResourceMeterMode,
  );
}

const METER_ICONS: Record<ResourceMeterKind, LucideIcon> = {
  cpu: CpuIcon,
  memory: MemoryStickIcon,
  disk: HardDriveIcon,
};

const BAR_CLASS: Record<ResourceMeterLevel, string> = {
  normal: "bg-muted-foreground/45",
  warning: "bg-warning",
  critical: "bg-destructive",
};

const ICON_CLASS: Record<ResourceMeterLevel, string> = {
  normal: "text-muted-foreground/70",
  warning: "text-warning",
  critical: "text-destructive",
};

type MeterMenuItem = Exclude<ResourceMeterMode, "hidden"> | "hide";

/**
 * CPU, memory and disk usage of the machine the primary environment runs on, at the foot of the
 * sidebar. Samples only while the window is visible, and not at all once hidden.
 */
export const SidebarResourceMeters = memo(function SidebarResourceMeters() {
  const [mode, setMode] = useResourceMeterMode();
  const environmentId = usePrimaryEnvironmentId();
  if (mode === "hidden" || environmentId === null) return null;
  return <ResourceMetersPanel environmentId={environmentId} mode={mode} onModeChange={setMode} />;
});

/** The footer button that brings hidden meters back; renders nothing while they show. */
export const SidebarResourceMetersRestoreItem = memo(function SidebarResourceMetersRestoreItem() {
  const [mode, setMode] = useResourceMeterMode();
  const gt = useGT();
  if (mode !== "hidden") return null;
  const label = gt("Show system resources");
  return (
    <SidebarMenuItem className="shrink-0">
      <SharedTooltipTrigger
        render={
          <SidebarMenuButton aria-label={label} onClick={() => setMode("detailed")} size="icon">
            <GaugeIcon />
          </SidebarMenuButton>
        }
        label={label}
      />
    </SidebarMenuItem>
  );
});

function ResourceMetersPanel({
  environmentId,
  mode,
  onModeChange,
}: {
  environmentId: EnvironmentId;
  mode: Exclude<ResourceMeterMode, "hidden">;
  onModeChange: (mode: ResourceMeterMode) => void;
}) {
  const gt = useGT();
  const query = useEnvironmentQuery(serverEnvironment.hostResources({ environmentId, input: {} }));

  const refreshIfVisible = useEffectEvent(() => {
    if (getDocumentActivity().visible) query.refresh();
  });
  useEffect(() => {
    const timer = window.setInterval(refreshIfVisible, RESOURCE_METER_POLL_MS);
    const stopWatchingReturn = subscribeDocumentReturn(refreshIfVisible);
    return () => {
      window.clearInterval(timer);
      stopWatchingReturn();
    };
  }, []);

  // A machine that cannot report resources has nothing to show.
  if (query.data === null && query.error !== null) return null;

  const meters = resourceMeters(query.data);
  const labels: Record<ResourceMeterKind, string> = {
    cpu: gt("CPU"),
    memory: gt("Memory"),
    disk: gt("Disk"),
  };
  const shortLabels: Record<ResourceMeterKind, string> = {
    cpu: gt("CPU", { $context: "short label for processor usage" }),
    memory: gt("MEM", { $context: "short label for memory usage" }),
    disk: gt("DSK", { $context: "short label for disk usage" }),
  };

  const tooltipFor = (meter: ResourceMeter): ReactNode => {
    const warnings: Record<ResourceMeterKind, string> = {
      cpu: gt("Under heavy load"),
      memory: gt("Memory is nearly full"),
      disk: gt("Disk is nearly full"),
    };
    const warning = meter.level === "normal" ? null : warnings[meter.kind];
    let detail: string | null = null;
    if (meter.kind === "cpu" && query.data !== null) {
      detail = gt("{count} cores", { count: query.data.cpuCount });
    } else if (meter.kind !== "cpu" && meter.availableBytes !== null) {
      detail = gt("{amount} free", { amount: formatBytes(meter.kind, meter.availableBytes) });
    }
    return (
      <span className="flex flex-col gap-0.5">
        <span>
          {labels[meter.kind]}
          {meter.value === null ? null : `: ${meter.value}`}
        </span>
        {detail === null ? null : <span className="text-muted-foreground">{detail}</span>}
        {warning === null ? null : <span>{warning}</span>}
      </span>
    );
  };

  const showMenu = async (position: { x: number; y: number }, source: ContextMenuSource) => {
    const api = readLocalApi();
    if (!api) return;
    const items: ContextMenuItem<MeterMenuItem>[] = [
      { id: "detailed", label: gt("Detailed"), checked: mode === "detailed" },
      { id: "compact", label: gt("Compact"), checked: mode === "compact" },
      { id: "hide", label: gt("Hide"), separatorBefore: true },
    ];
    const clicked = await settlePromise(() => api.contextMenu.show(items, position, source));
    if (clicked._tag === "Failure" || clicked.value === null) return;
    onModeChange(clicked.value === "hide" ? "hidden" : clicked.value);
  };
  const handleContextMenu = (event: MouseEvent<HTMLDivElement>) => {
    event.preventDefault();
    void showMenu({ x: event.clientX, y: event.clientY }, contextMenuSourceOf(event));
  };

  const nextMode = toggledResourceMeterMode(mode);
  const toggleLabel = nextMode === "compact" ? gt("Show compact") : gt("Show details");
  const toggle = (
    <SharedTooltipTrigger
      render={
        <Button
          aria-label={toggleLabel}
          className="shrink-0 text-muted-foreground/70 hover:text-foreground"
          onClick={() => onModeChange(nextMode)}
          onKeyDown={openContextMenuFromKeyboard}
          size="icon-micro"
          variant="ghost"
        />
      }
      label={
        <span className="flex flex-col gap-0.5">
          <span>{toggleLabel}</span>
          <span className="text-muted-foreground">{gt("Right-click for more options")}</span>
        </span>
      }
    >
      {nextMode === "compact" ? <ChevronsDownUpIcon /> : <ChevronsUpDownIcon />}
    </SharedTooltipTrigger>
  );

  return (
    <div
      aria-label={gt("System resources")}
      className="flex items-center gap-1.5 px-2 pt-1 pb-0.5 text-[11px] text-muted-foreground"
      data-resource-meters={mode}
      onContextMenu={handleContextMenu}
      role="group"
    >
      {mode === "detailed" ? (
        <div className="grid min-w-0 flex-1 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1">
          {meters.map((meter) => (
            <DetailedMeterRow
              key={meter.kind}
              label={shortLabels[meter.kind]}
              accessibleLabel={labels[meter.kind]}
              meter={meter}
              tooltip={tooltipFor(meter)}
            />
          ))}
        </div>
      ) : (
        <div className="flex min-w-0 flex-1 items-center justify-between gap-2">
          {meters.map((meter) => (
            <CompactMeter
              key={meter.kind}
              accessibleLabel={labels[meter.kind]}
              meter={meter}
              tooltip={tooltipFor(meter)}
            />
          ))}
        </div>
      )}
      {toggle}
    </div>
  );
}

function meterAriaProps(meter: ResourceMeter, label: string) {
  return {
    role: "meter",
    "aria-label": label,
    "aria-valuemin": 0,
    "aria-valuemax": 100,
    ...(meter.fraction === null ? {} : { "aria-valuenow": Math.round(meter.fraction * 100) }),
    ...(meter.value === null ? {} : { "aria-valuetext": meter.value }),
  } as const;
}

function LevelIcon({ level }: { level: ResourceMeterLevel }) {
  if (level === "normal") return null;
  return <TriangleAlertIcon aria-hidden className={cn("size-3 shrink-0", ICON_CLASS[level])} />;
}

function DetailedMeterRow({
  label,
  accessibleLabel,
  meter,
  tooltip,
}: {
  label: string;
  accessibleLabel: string;
  meter: ResourceMeter;
  tooltip: ReactNode;
}) {
  return (
    <SharedTooltipTrigger
      render={<div className="col-span-3 grid grid-cols-subgrid items-center" />}
      label={tooltip}
      side="right"
    >
      <span className="font-medium tracking-wide">{label}</span>
      <div
        {...meterAriaProps(meter, accessibleLabel)}
        className="h-1 overflow-hidden rounded-full bg-muted-foreground/15"
      >
        <div
          className={cn(
            "h-full rounded-full transition-[width,background-color] duration-500 ease-out motion-reduce:transition-none",
            BAR_CLASS[meter.level],
          )}
          style={{ width: `${meter.fraction === null ? 0 : meter.fraction * 100}%` }}
        />
      </div>
      <span className="flex items-center justify-end gap-1 tabular-nums">
        <LevelIcon level={meter.level} />
        {meter.value ?? "—"}
      </span>
    </SharedTooltipTrigger>
  );
}

function CompactMeter({
  accessibleLabel,
  meter,
  tooltip,
}: {
  accessibleLabel: string;
  meter: ResourceMeter;
  tooltip: ReactNode;
}) {
  const Icon = meter.level === "normal" ? METER_ICONS[meter.kind] : TriangleAlertIcon;
  return (
    <SharedTooltipTrigger
      render={
        <div
          {...meterAriaProps(meter, accessibleLabel)}
          className="flex min-w-0 items-center gap-1 tabular-nums"
        />
      }
      label={tooltip}
      side="top"
    >
      <Icon aria-hidden className={cn("size-3 shrink-0", ICON_CLASS[meter.level])} />
      <span className="truncate">{meter.compactValue ?? "—"}</span>
    </SharedTooltipTrigger>
  );
}
