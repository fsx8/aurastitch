import React from "react";
import { formatKeyCombo } from "../../shortcuts/keys";
import type { PtMenuItem } from "../shell/menuTree";

/**
 * Binds the Pt* chrome (menu bar, toolbar, sidebar) to the frontend command
 * system: one `run` funnel, one enablement source (the command snapshot), and
 * one accelerator formatter.
 */
export function usePtCommandBridge(args: {
  runCommand: (commandId: string) => Promise<void>;
  enabledById: Record<string, boolean>;
}) {
  const { runCommand, enabledById } = args;

  const run = React.useCallback(
    (commandId: string) => {
      if (commandId.startsWith("role:")) return;
      void runCommand(commandId);
    },
    [runCommand],
  );

  /** A menu entry is disabled when carried disabled or the snapshot says so. */
  const isEntryDisabled = React.useCallback(
    (entry: PtMenuItem): boolean => {
      if (entry.disabled) return true;
      if (entry.id.startsWith("role:")) return false;
      return enabledById[entry.id] === false;
    },
    [enabledById],
  );

  const formatAccel = React.useCallback((accel: string) => formatKeyCombo(accel), []);

  return { run, isEntryDisabled, formatAccel };
}
