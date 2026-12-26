import React from "react";
import { useShallow } from "zustand/react/shallow";
import { appInvoke } from "../../runtime";
import { useAppStore } from "../store";
import type {
  BatchListDetailResponse,
  CacheStatsResponse,
  MonitorPreviewStatusResponse,
  ProjectStateResponse,
  RecoveryPointResponse,
  RecipeSummary,
} from "../types";

export function useProjectStateActions() {
  const {
    prefsDraft,
    sessionRestoreEnabled,
    applyProjectState,
    setBuiltinRecipes,
    setRecoveryPoints,
    setCacheStats,
    setMonitorPreviewStatus,
    setBatchListDetails,
    setError,
  } = useAppStore(
    useShallow((store) => ({
      prefsDraft: store.prefsDraft,
      sessionRestoreEnabled: store.sessionRestoreEnabled,
      applyProjectState: store.applyProjectState,
      setBuiltinRecipes: store.setBuiltinRecipes,
      setRecoveryPoints: store.setRecoveryPoints,
      setCacheStats: store.setCacheStats,
      setMonitorPreviewStatus: store.setMonitorPreviewStatus,
      setBatchListDetails: store.setBatchListDetails,
      setError: store.setError,
    })),
  );

  const refreshMonitorPreviewStatus = React.useCallback(async () => {
    try {
      const status = await appInvoke<MonitorPreviewStatusResponse>(
        "settings_get_monitor_preview_status",
      );
      setMonitorPreviewStatus(status);
    } catch {
      setMonitorPreviewStatus(null);
    }
  }, [setMonitorPreviewStatus]);

  const refreshProject = React.useCallback(async () => {
    const nextState = await appInvoke<ProjectStateResponse>("project_get");
    applyProjectState(nextState);
    await refreshMonitorPreviewStatus();

    try {
      const recipes = await appInvoke<RecipeSummary[]>("recipes_list_builtin");
      setBuiltinRecipes(recipes);
    } catch {
      setBuiltinRecipes([]);
    }

    try {
      const points = await appInvoke<RecoveryPointResponse[]>("project_list_recovery_points");
      setRecoveryPoints(points);
    } catch {
      setRecoveryPoints([]);
    }

    try {
      const stats = await appInvoke<CacheStatsResponse>("cache_stats");
      setCacheStats(stats);
    } catch {
      setCacheStats(null);
    }
  }, [
    applyProjectState,
    refreshMonitorPreviewStatus,
    setBuiltinRecipes,
    setCacheStats,
    setRecoveryPoints,
  ]);

  const savePreferencesDraft = React.useCallback(async () => {
    if (!prefsDraft) return;
    // Capture the draft first: applyProjectState below resets prefsDraft from
    // backend values and would silently wipe edits made while the first IPC
    // was in flight.
    const draft = prefsDraft;
    const refreshed = await appInvoke<ProjectStateResponse>("settings_set_restore_last_session", {
      enabled: sessionRestoreEnabled,
    });
    applyProjectState(refreshed);
    // Errors must surface: swallowing them loses the user's edits silently.
    await appInvoke("settings_set_preferences", { preferences: draft }).catch((error) =>
      setError(String(error)),
    );
    await refreshProject();
    await refreshMonitorPreviewStatus();
  }, [
    applyProjectState,
    prefsDraft,
    refreshMonitorPreviewStatus,
    refreshProject,
    sessionRestoreEnabled,
    setError,
  ]);

  const loadBatchListDetail = React.useCallback(
    async (path: string) => {
      const detail = await appInvoke<BatchListDetailResponse>("batch_list_get", { path });
      setBatchListDetails([detail]);
      return detail;
    },
    [setBatchListDetails],
  );

  const loadBatchListDetails = React.useCallback(
    async (paths: string[]) => {
      const uniquePaths = Array.from(new Set(paths));
      const settled = await Promise.allSettled(
        uniquePaths.map((path) => appInvoke<BatchListDetailResponse>("batch_list_get", { path })),
      );
      const details = settled
        .filter(
          (result): result is PromiseFulfilledResult<BatchListDetailResponse> =>
            result.status === "fulfilled",
        )
        .map((result) => result.value);
      const failures = settled
        .map((result, index) => ({ result, path: uniquePaths[index] }))
        .filter(
          (entry): entry is { result: PromiseRejectedResult; path: string } =>
            entry.result.status === "rejected",
        );
      setBatchListDetails(details);
      return { details, failures };
    },
    [setBatchListDetails],
  );

  return {
    loadBatchListDetail,
    loadBatchListDetails,
    refreshMonitorPreviewStatus,
    refreshProject,
    savePreferencesDraft,
  };
}
