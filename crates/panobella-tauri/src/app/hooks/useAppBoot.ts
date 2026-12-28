import React from "react";
import { appInvoke } from "../../runtime";
import type { UiModeTabId } from "../../uiMode";
import { normalizeUiTabId } from "../../uiMode";
import type {
  JobSummary,
  LaunchContextResponse,
  OpenTargetKind,
  ProjectStateResponse,
  RecipeSummary,
} from "../types";

type PanelTab = { id: UiModeTabId; label: string; enabled: boolean };

type UseAppBootArgs = {
  launchContext: LaunchContextResponse | null;
  tabStorageKey: string;
  state: ProjectStateResponse | null;
  batchListPath: string | null;
  tab: UiModeTabId;
  tabs: PanelTab[];
  loadBatchListDetail: (path: string) => Promise<unknown>;
  refreshMonitorPreviewStatus: () => Promise<void>;
  applyProjectState: (state: ProjectStateResponse) => void;
  setJobs: (value: JobSummary[]) => void;
  setBuiltinRecipes: (value: RecipeSummary[]) => void;
  setTab: (tab: UiModeTabId) => void;
  setError: (message: string | null) => void;
};

export function useAppBoot({
  launchContext,
  tabStorageKey,
  state,
  batchListPath,
  tab,
  tabs,
  loadBatchListDetail,
  refreshMonitorPreviewStatus,
  applyProjectState,
  setJobs,
  setBuiltinRecipes,
  setTab,
  setError,
}: UseAppBootArgs) {
  const fallbackTabForMode = React.useCallback(
    (tabId: UiModeTabId, nextTabs: PanelTab[]): UiModeTabId => {
      // Utility pages (batch/diagnostics) are not sidebar panels and are
      // always reachable; only panel tabs fall back when disabled.
      if (!nextTabs.some((candidate) => candidate.id === tabId)) {
        return tabId;
      }
      if (nextTabs.some((candidate) => candidate.id === tabId && candidate.enabled)) {
        return tabId;
      }
      // Sidebar order is static; Project Assistant is the always-enabled
      // landing panel.
      return nextTabs.find((candidate) => candidate.enabled)?.id ?? "project_assistant";
    },
    [],
  );

  const tabsRef = React.useRef(tabs);

  React.useEffect(() => {
    tabsRef.current = tabs;
  }, [tabs]);

  React.useEffect(() => {
    if (launchContext?.kind === "batch_list" && launchContext.path) {
      loadBatchListDetail(launchContext.path)
        .then(() => setTab("batch_stitcher"))
        .catch((error) => setError(String(error)));
      return;
    }
    if (launchContext?.kind === "unsupported" && launchContext.message) {
      setError(launchContext.message);
    }
  }, [launchContext, loadBatchListDetail, setError, setTab]);

  React.useEffect(() => {
    const targetPath = state?.project_path ?? batchListPath ?? null;
    const targetKind: OpenTargetKind | null = state?.project_path
      ? "project"
      : batchListPath
        ? "batch_list"
        : null;
    if (!targetPath || !targetKind) {
      return;
    }

    const syncTarget = () =>
      appInvoke("app_register_session_target", {
        path: targetPath,
        kind: targetKind,
      }).catch(() => {});

    void syncTarget();
    const timer = window.setInterval(syncTarget, 15000);
    return () => window.clearInterval(timer);
  }, [batchListPath, state?.project_path]);

  const [booted, setBooted] = React.useState(false);

  React.useEffect(() => {
    async function boot() {
      try {
        const [projectState, jobs, recipes] = await Promise.all([
          appInvoke<ProjectStateResponse>("project_get"),
          appInvoke<JobSummary[]>("jobs_list"),
          appInvoke<RecipeSummary[]>("recipes_list_builtin").catch(() => [] as RecipeSummary[]),
        ]);
        applyProjectState(projectState);
        setJobs(jobs);
        setBuiltinRecipes(recipes);
        await refreshMonitorPreviewStatus();

        // Empty projects keep only the panels that do not need images
        // enabled (Project Assistant / Source Images / Project Settings).
        const allowed = new Set<UiModeTabId>(
          tabsRef.current.filter((candidate) => candidate.enabled).map((candidate) => candidate.id),
        );

        const savedTabRaw = localStorage.getItem(tabStorageKey);
        const savedTab = savedTabRaw ? normalizeUiTabId(savedTabRaw) : null;
        // Utility pages (batch/diagnostics) are always valid; panels must be
        // enabled for the current project.
        if (
          savedTab &&
          (allowed.has(savedTab) || !tabsRef.current.some((candidate) => candidate.id === savedTab))
        ) {
          setTab(savedTab);
        }
      } catch (error) {
        setError(String(error));
      }
    }

    void boot().finally(() => setBooted(true));
  }, [
    applyProjectState,
    refreshMonitorPreviewStatus,
    setBuiltinRecipes,
    setError,
    setJobs,
    setTab,
    tabStorageKey,
  ]);

  React.useEffect(() => {
    if (!state && !batchListPath) {
      return;
    }
    localStorage.setItem(tabStorageKey, tab);
  }, [batchListPath, state, tab, tabStorageKey]);

  React.useEffect(() => {
    const fallback = fallbackTabForMode(tab, tabs);
    if (fallback === tab) {
      return;
    }

    setTab(fallback);
  }, [fallbackTabForMode, tab, tabs, setTab]);

  return { booted };
}
