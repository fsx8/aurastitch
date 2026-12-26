import React from "react";
import {
  DEFAULT_PROJECT_UI_STATE,
  loadProjectUiState,
  saveProjectUiState,
  type ProjectUiStateV1,
} from "../projectUiState";
import type { UiModeTabId } from "../../uiMode";

type Args = {
  projectKey: string;
  tab: UiModeTabId;
  latestKnownOutput: string | null;
  exportLegacyQtvr: boolean;
  setExportLegacyQtvr: (value: boolean) => void;
};

/**
 * Per-project UI persistence (export prefs). The operations-tray key retired
 * with the tray; the refine-inspector keys retired with those
 * surfaces — persisted copies of retired keys are ignored, not
 * reused (see `projectUiState.ts`).
 */
export function useProjectUiStatePersistence(args: Args) {
  const {
    projectKey,
    latestKnownOutput,
    exportLegacyQtvr,
    setExportLegacyQtvr,
  } = args;
  const projectUiLoadedKeyRef = React.useRef<string | null>(null);
  const projectUiStateRef = React.useRef<ProjectUiStateV1>(DEFAULT_PROJECT_UI_STATE);

  React.useEffect(() => {
    const persisted = loadProjectUiState(localStorage, projectKey);
    projectUiLoadedKeyRef.current = projectKey;
    projectUiStateRef.current = persisted;
    setExportLegacyQtvr(persisted.export.legacy_qtvr);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectKey]);
  // Known-benign hazard (review 2026-10-01): on a projectKey change, the
  // save effect below runs in the same commit while `latestKnownOutput`
  // still holds the PREVIOUS project's output, so the old output path can
  // be persisted under the new key. Harmless today — only `legacy_qtvr` is
  // read back (the output path is write-only) — but a reader of
  // `latest_output_path` must not trust it across project switches until
  // this is tightened.

  React.useEffect(() => {
    if (projectUiLoadedKeyRef.current !== projectKey) {
      return;
    }

    const nextProjectUiState: ProjectUiStateV1 = {
      version: 1,
      export: {
        legacy_qtvr: exportLegacyQtvr,
        latest_output_path: latestKnownOutput?.trim() || projectUiStateRef.current.export.latest_output_path,
      },
    };

    projectUiStateRef.current = nextProjectUiState;
    saveProjectUiState(localStorage, projectKey, nextProjectUiState);
  }, [exportLegacyQtvr, latestKnownOutput, projectKey]);
}
