import React from "react";
import { appInvoke } from "../../runtime";
import { markRecoveryPromptRaised, recoveryPromptAlreadyRaised } from "../recoveryPromptGate";
import type { ProjectStateResponse } from "../types";

/** Raises the recovery dialog when it is needed and restores what is chosen there. */
export function useRecoveryActions(args: {
  state: ProjectStateResponse | null;
  applyProjectState: (state: ProjectStateResponse) => void;
  refreshProject: () => Promise<void>;
  setRecoveryOpen: (open: boolean) => void;
  setError: (message: string | null) => void;
}) {
  const { state, applyProjectState, refreshProject, setRecoveryOpen, setError } = args;

  // A crash during *untitled* work leaves the config-dir
  // autosave behind, but boot restores the last saved project on top of it.
  // When that marker is set, raise the recovery dialog once so the "Restore
  // autosave" offer (which restores the untitled autosave) is visible.
  // The once-gate lives in module scope
  // (recoveryPromptGate) — a `useRef` reset on remount and the dialog
  // re-raised mid-session after a webview reload. At most one prompt per
  // webview session.
  const [recoveryRestoreUntitled, setRecoveryRestoreUntitled] = React.useState(false);
  React.useEffect(() => {
    if (recoveryPromptAlreadyRaised()) return;
    if (!state || !state.project_path || !state.untitled_autosave_available) return;
    markRecoveryPromptRaised();
    setRecoveryRestoreUntitled(true);
    setRecoveryOpen(true);
  }, [state, setRecoveryOpen]);

  const restore = async (command: string, commandArgs: Record<string, unknown>) => {
    try {
      applyProjectState(await appInvoke<ProjectStateResponse>(command, commandArgs));
      await refreshProject();
    } catch (error: unknown) {
      setError(String(error));
    }
  };

  return {
    recoveryRestoreUntitled,
    onRestoreAutosave: async () => {
      const which = recoveryRestoreUntitled ? "untitled" : undefined;
      setRecoveryRestoreUntitled(false);
      await restore("project_restore_autosave", { which });
    },
    onRestorePoint: (snapshotPath: string) =>
      restore("project_restore_recovery_point_to_disk", { snapshot_path: snapshotPath }),
  };
}
