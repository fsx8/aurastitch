import React from "react";
import { useShallow } from "zustand/react/shallow";
import { appInvoke } from "../runtime";
import { useAppStore } from "../store";
import type { JobDetail, ProjectStateResponse } from "../types";
import { useProjectStateActions } from "./useProjectStateActions";

import type { RecentFileEntry } from "../types/project";

export function useRecentOpenActions(confirmDiscardDirty: () => Promise<boolean>) {
  const {
    applyProjectState,
    setError,
    resetTransientUi,
    setTab,
    setSessionRestoreEnabled,
    setSelectedJobId,
    setSelectedJobDetail,
  } = useAppStore(
    useShallow((store) => ({
      applyProjectState: store.applyProjectState,
      setError: store.setError,
      resetTransientUi: store.resetTransientUi,
      setTab: store.setTab,
      setSessionRestoreEnabled: store.setSessionRestoreEnabled,
      setSelectedJobId: store.setSelectedJobId,
      setSelectedJobDetail: store.setSelectedJobDetail,
    })),
  );
  const { loadBatchListDetail } = useProjectStateActions();

  const openProjectByPath = React.useCallback(
    async (path: string, options?: { keepAutosave?: boolean }) => {
      setError(null);
      try {
        if (!(await confirmDiscardDirty())) return;
        const nextState = await appInvoke<ProjectStateResponse>("project_open", {
          path,
          ...(options?.keepAutosave ? { keep_autosave: true } : null),
        });
        applyProjectState(nextState);
        setSessionRestoreEnabled(nextState.session_restore_enabled);
        // Clear per-project UI state (selection, export path, metadata fix
        // target, CP assistant report) so nothing leaks across projects.
        resetTransientUi();
        setTab("project_assistant");
      } catch (error) {
        setError(String(error));
      }
    },
    [
      applyProjectState,
      confirmDiscardDirty,
      resetTransientUi,
      setError,
      setSessionRestoreEnabled,
      setTab,
    ],
  );

  const openRecentFile = React.useCallback(
    async (entry: RecentFileEntry) => {
      setError(null);
      try {
        if (entry.kind === "project") {
          await openProjectByPath(entry.path);
          return;
        }
        if (entry.kind === "batch_list") {
          await loadBatchListDetail(entry.path);
          setTab("batch_stitcher");
          return;
        }
        await appInvoke("app_open_path_in_new_window", { path: entry.path });
      } catch (error) {
        setError(String(error));
      }
    },
    [loadBatchListDetail, openProjectByPath, setError, setTab],
  );

  const selectJob = React.useCallback(
    async (jobId: string) => {
      setSelectedJobId(jobId);
      try {
        const detail = await appInvoke<JobDetail>("job_get", { job_id: jobId });
        setSelectedJobDetail(detail);
      } catch {
        setSelectedJobDetail(null);
      }
    },
    [setSelectedJobDetail, setSelectedJobId],
  );

  const cancelJob = React.useCallback(async (jobId: string) => {
    try {
      await appInvoke("job_cancel", { job_id: jobId });
    } catch {
      // ignore cancellation errors here; the live job stream will reconcile state
    }
  }, []);

  return {
    cancelJob,
    openProjectByPath,
    openRecentFile,
    selectJob,
  };
}
