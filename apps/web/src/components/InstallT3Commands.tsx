import { T } from "gt-react";
import { cn } from "~/lib/utils";

import { CommandBlock } from "./CommandBlock";

/**
 * Local daemon setup command display (external remote-install URLs omitted in KingsCode).
 */
export function InstallT3Commands({
  command,
  className,
}: {
  readonly command: string;
  readonly className?: string;
}) {
  return (
    <div className={cn("space-y-2", className)}>
      <p className="text-xs text-muted-foreground">
        <T>Run the KingsCode daemon command below:</T>
      </p>
      <CommandBlock command={command} />
    </div>
  );
}
