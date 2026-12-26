import React, { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import { DialogsOutlet, useDialogs } from "../components/dialogs/useDialogs";
import { CommandPalette } from "../components/CommandPalette";
import { ShortcutsDialog } from "../components/ShortcutsDialog";
import { parseJobResult } from "../components/job-center/parse";
import { useI18n, useTr } from "../i18n";
import { useAppTheme } from "../theme";
import { appInvoke, appSetWindowTitle, hasDesktopRuntime } from "../runtime";
import { buildPtPanels } from "../workbench/shell/panels";
import { MainShell } from "../workbench/shell/MainShell";
import { usePtCommandBridge } from "../workbench/hooks/usePtCommandBridge";
import { RecentProjectsDialog } from "../workbench/dialogs/RecentProjectsDialog";
import { PreferencesDialog } from "../workbench/dialogs/PreferencesDialog";
import { JobProgressDialog } from "../workbench/dialogs/JobProgressDialog";
import { useAppBoot } from "./hooks/useAppBoot";
import { recoveryPromptAlreadyRaised, markRecoveryPromptRaised } from "./recoveryPromptGate";
import { useAppCommandSystem } from "./hooks/useAppCommandSystem";
import { useProjectUiStatePersistence } from "./hooks/useProjectUiStatePersistence";
import { useAppShellEffects } from "./hooks/useAppShellEffects";
import { useJobEvents } from "./hooks/useJobEvents";
import { useLatestValue } from "./hooks/useLatestValue";
import { usePersistUiMode } from "./hooks/usePersistUiMode";
import { useProjectDropHandling } from "./hooks/useProjectDropHandling";
import { useProjectStateActions } from "./hooks/useProjectStateActions";
import { useRecentOpenActions } from "./hooks/useRecentOpenActions";
import { useWindowCloseGuards } from "./hooks/useWindowCloseGuards";
import { normalizePreferences } from "./preferences";
import { selectAppShellState } from "./selectors";
import { useStaleSolutionGate } from "./StaleSolutionGate";
import { usePlanarSuggestion } from "./hooks/usePlanarSuggestion";
import { useUiModeGate, isSimpleModePanel } from "./hooks/useUiModeGate";
import { useAppStore } from "./store";
import { fileName } from "../lib/tabShared";
import type { UiMode } from "../uiMode";
import type { LaunchContextResponse, ProjectStateResponse } from "./types";

type AppShellProps = { launchContext?: LaunchContextResponse | null };

export function AppShell({ launchContext = null }: AppShellProps) {
  const { locale, setLocale } = useI18n();
  const tr = useTr();
  const dialogs = useDialogs();
  const { loadBatchListDetail, loadBatchListDetails, refreshMonitorPreviewStatus, refreshProject } = useProjectStateActions();
  const {
      projectState: state,
      error,
      recoveryPoints,
      selectedJobId,
      selectedJobDetail,
      selectedImageIds,
      tab,
      exportOutPath,
      exportLegacyQtvr,
      exportFormat,
      exportIndividualLayers,
      exportFormatOptions,
      sourceImagesView,
      setSourceImagesView,
    pathsText,
    saveAsPath,
    prefsDraft,
    batchListDetails,
    dualFisheye,
    fisheyeModel,
    paletteOpen,
    shortcutsOpen,
      helpOpen,
      helpId,
      keymapOverrides,
      layout,
      recentOpen,
      recoveryOpen,
      aboutOpen,
      recentProjects,
      recentFiles,
      editorDetailApi,
      setProjectState,
    applyProjectState,
    setError,
    setJobs,
    setSelectedJobDetail,
    setBuiltinRecipes,
    setTab,
    setPathsText,
    setSelectedImageIds,
    setLensDatabaseOpen,
    setCameraDatabaseOpen,
    setRecipesOpen,
    setAuraDialogOpen,
    upsertJob,
    resetTransientUi,
    setExportLegacyQtvr,
    setMetadataFixPath,
    setPrefsDraft,
    setBatchListDetails,
    setSessionRestoreEnabled,
    setGpuDevices,
    setGpuDevicesError,
    setGpuDevicesLoaded,
    setDropActive,
    setPaletteOpen,
    setShortcutsOpen,
    setHelpOpen,
      setHelpId,
      setKeymapOverrides,
      setLayout,
      setRecentOpen,
      setRecoveryOpen,
      setAboutOpen,
  } = useAppStore(
    useShallow(selectAppShellState)
  );

  const projectKey = state?.project_path ?? "untitled";
  const [preferencesOpen, setPreferencesOpen] = React.useState(false);
  const effectivePreferences = useMemo(
    () => normalizePreferences(prefsDraft ?? state?.preferences),
    [prefsDraft, state?.preferences]
  );

  // Theme follows the persisted preference (dark default); the
  // switch UI itself lands with the Preferences dialog in E6.
  useAppTheme(effectivePreferences.theme);

  const tabStorageKey = `aurastitch.tab.${projectKey}`;
  const uiMode = effectivePreferences.ui_mode;
  const helpLabel = React.useCallback((topic: string) => tr("Help: {topic}", { topic }), [tr]);
  const batchListPath = batchListDetails[0]?.path ?? null;
  const latestKnownOutput = useMemo(
    () => parseJobResult(selectedJobDetail?.result_json ?? null)?.outputPath ?? null,
    [selectedJobDetail?.result_json]
  );
  const latestOutputRef = useLatestValue<string | null>(latestKnownOutput);

  const persistUiMode = usePersistUiMode({
    prefsDraft,
    projectState: state,
    setPrefsDraft,
    setProjectState,
    setError,
  });

  // "Control points modified but not optimized" warning before
  // preview/create; the PtAlert renders inside this shell.
  const staleGate = useStaleSolutionGate({
    prefsDraft,
    projectState: state,
    setPrefsDraft,
    setProjectState,
    setError,
  });

  // PlanarMosaic suggestion: a dismissible banner
  // after an align job whose rotation-only solve landed poorly; offers the
  // mode switch, never applies it automatically.
  const planarSuggestion = usePlanarSuggestion({
    prefsDraft,
    projectState: state,
    setPrefsDraft,
    setProjectState,
    setError,
  });

  // The Simple-mode switch warning (lists the hidden-advanced
  // indicators; our OK switches the mode without resetting anything).
  const uiModeGate = useUiModeGate({
    prefsDraft,
    projectState: state,
    setPrefsDraft,
    setProjectState,
    setError,
    persistUiMode,
  });

  const { requestUiMode } = uiModeGate;
  const uiModeGateRef = useLatestValue(requestUiMode);

  // Simple mode reduces the sidebar to the wizard flow surfaces.
  const panels = useMemo(
    () => buildPtPanels(state?.project, tr, uiMode),
    [state?.project, tr, uiMode]
  );

  // Refs so global shortcut handling always sees the latest UI state.
  const stateRef = useLatestValue<ProjectStateResponse | null>(state);
  const tabRef = useLatestValue(tab);
  const selectedImageIdsRef = useLatestValue(selectedImageIds);
  const tabsRef = useLatestValue(panels);
  const layoutRef = useLatestValue(layout);
  const paletteOpenRef = useLatestValue(paletteOpen);
  const shortcutsOpenRef = useLatestValue(shortcutsOpen);
  const dualFisheyeRef = useLatestValue(dualFisheye);
  const fisheyeModelRef = useLatestValue(fisheyeModel);
  const editorDetailApiRef = useLatestValue(editorDetailApi);

  const {
    confirmDiscardDirty,
    commandActions,
    commands,
    effectiveKeymap,
    enabledById,
    runCommand,
    bindShortcut,
    unbindShortcut,
    resetShortcuts,
  } = useAppCommandSystem({
    tr,
    dialogs,
    state,
    stateRef,
    tab,
    tabRef,
    tabs: panels,
    tabsRef,
    layout,
    layoutRef,
    paletteOpen,
    paletteOpenRef,
    shortcutsOpen,
    shortcutsOpenRef,
    dualFisheyeRef,
    fisheyeModelRef,
    editorDetailApi,
    editorDetailApiRef,
    latestOutputRef,
    latestKnownOutput,
    exportLegacyQtvr,
    exportFormat,
    exportIndividualLayers,
    exportFormatOptions,
    setSourceImagesView,
    applyProjectState,
    setError,
    setSelectedImageIds,
    selectedImageIds,
    selectedImageIdsRef,
    setLensDatabaseOpen,
    setCameraDatabaseOpen,
    setRecipesOpen,
    setAuraDialogOpen,
    upsertJob,
    resetTransientUi,
    saveAsPath,
    setBatchListDetails,
    setTab,
    setLayout,
    setPaletteOpen,
    setShortcutsOpen,
    setHelpId,
    setHelpOpen,
    setPreferencesOpen,
    setRecentOpen,
    setRecoveryOpen,
    setAboutOpen,
    uiModeGateRef,
    staleGateRef: staleGate.gateRef,
    keymapOverrides,
    setKeymapOverrides,
  });

  /** UI-mode switches: through the mode-switch gate; Simple mode lands on the
   * Project Assistant when the active panel is a hidden advanced one. */
  const applyUiMode = React.useCallback(
    async (mode: UiMode) => {
      const applied = await requestUiMode(mode);
      if (applied === "simple" && !isSimpleModePanel(tabRef.current)) {
        setTab("project_assistant");
      }
    },
    [requestUiMode, tabRef, setTab]
  );

  const menuBridge = usePtCommandBridge({ runCommand, enabledById });

  const { openProjectByPath, openRecentFile } = useRecentOpenActions(confirmDiscardDirty);
  const dropHandlers = useProjectDropHandling({
    dialogs,
    tr,
    pathsText,
    stateRef,
    loadBatchListDetails,
    applyProjectState,
    setError,
    setSelectedImageIds,
    setBatchListDetails,
    setPathsText,
    setTab,
    setDropActive,
  });

  useAppBoot({
    launchContext,
    tabStorageKey,
    state,
    batchListPath,
    tab,
    tabs: panels,
    loadBatchListDetail,
    refreshMonitorPreviewStatus,
    applyProjectState,
    setJobs,
    setBuiltinRecipes,
    setTab,
    setError,
  });
  useAppShellEffects({
    locale,
    preferredLanguage: effectivePreferences.language,
    setLocale,
    exportOutPath,
    setMetadataFixPath,
    sessionRestoreEnabled: state?.session_restore_enabled,
    setSessionRestoreEnabled,
    setGpuDevices,
    setGpuDevicesError,
    setGpuDevicesLoaded,
    layout,
    keymapOverrides,
  });
  useWindowCloseGuards({ tr, dialogs, stateRef });
  useJobEvents({ selectedJobId, setJobs, setSelectedJobDetail, onProjectChanged: refreshProject });

  useProjectUiStatePersistence({
    projectKey,
    tab,
    latestKnownOutput,
    exportLegacyQtvr,
    setExportLegacyQtvr,
  });

  // Dirty `*` in the OS window title.
  const projectLabel = state?.project_path
    ? fileName(state.project_path)
    : tr("Untitled project");
  const desiredTitle = `${state?.dirty ? "* " : ""}${projectLabel} — AuraStitch`;
  React.useEffect(() => {
    document.title = desiredTitle;
    appSetWindowTitle(desiredTitle);
  }, [desiredTitle]);
  // Re-assert the native title when the window regains
  // focus — a `setTitle` rejected at boot (IPC bridge not ready yet) used to
  // leave the OS title stale until the next project-state change.
  React.useEffect(() => {
    const refocus = (): void => appSetWindowTitle(desiredTitle);
    window.addEventListener("focus", refocus);
    return () => window.removeEventListener("focus", refocus);
  }, [desiredTitle]);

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

  // The browser harness (and browser-mock) has no native menu bar; render the
  // in-window equivalent from the shared menu tree there.
  const showInWindowMenuBar =
    !hasDesktopRuntime() ||
    !!(globalThis as { __AURASTITCH_PROFILE__?: unknown }).__AURASTITCH_PROFILE__;

  return (
    <div
      aria-label="app-drop-target"
      onDragEnter={dropHandlers.onDragEnter}
      onDragOver={dropHandlers.onDragOver}
      onDragLeave={dropHandlers.onDragLeave}
      onDrop={dropHandlers.onDrop}
      className="pt-root"
    >
      <CommandPalette
        open={paletteOpen}
        commands={commands}
        enabledById={enabledById}
        shortcutsByCommandId={effectiveKeymap.commandToKeys}
        onRun={runCommand}
        onClose={() => setPaletteOpen(false)}
      />
      <ShortcutsDialog
        open={shortcutsOpen}
        commands={commands}
        shortcutsByCommandId={effectiveKeymap.commandToKeys}
        defaultConflicts={effectiveKeymap.defaultConflicts}
        onBind={bindShortcut}
        onUnbind={unbindShortcut}
        onResetAll={resetShortcuts}
        onClose={() => setShortcutsOpen(false)}
      />

      <DialogsOutlet />

      {/* Stale-solution warning before preview/create. */}
      {staleGate.alert}

      {/* Simple-mode switch warning (no-reset deviation). */}
      {uiModeGate.alert}

      {/* Modal progress for align/optimize/create
          (replaces the retired operations tray). */}
      <JobProgressDialog />

      <RecentProjectsDialog
        open={recentOpen}
        tr={tr}
        recentProjects={recentProjects}
        recentFiles={recentFiles}
        onClose={() => setRecentOpen(false)}
        onOpenRecentProject={async (path) => {
          setRecentOpen(false);
          await openProjectByPath(path);
        }}
        onOpenRecentFile={async (entry) => {
          setRecentOpen(false);
          await openRecentFile(entry);
        }}
      />
      {/* The 7-tab Preferences dialog replaces the
          older settings modal (AppPreferencesPanel + preferences-panel/*). */}
      <PreferencesDialog open={preferencesOpen} onClose={() => setPreferencesOpen(false)} />

      <MainShell
        tr={tr}
        showInWindowMenuBar={showInWindowMenuBar}
        menuBridge={menuBridge}
        enabledById={enabledById}
        sourceImagesView={sourceImagesView}
        commandActions={commandActions}
        error={error}
        planarSuggestion={planarSuggestion.suggestion}
        planarSuggestionMessage={planarSuggestion.bannerMessage}
        onDismissPlanarSuggestion={planarSuggestion.dismiss}
        onSwitchToPlanarMosaic={() => void planarSuggestion.switchToPlanarMosaic()}
        tab={tab}
        panels={panels}
        uiMode={uiMode}
        layout={layout}
        recoveryOpen={recoveryOpen}
        aboutOpen={aboutOpen}
        helpOpen={helpOpen}
        helpId={helpId}
        recoveryPoints={recoveryPoints}
        helpLabel={helpLabel}
        launchContextRestoredSession={!!launchContext?.restored_session}
        recoveryRestoreUntitled={recoveryRestoreUntitled}
        onSetUiMode={(mode) => void applyUiMode(mode)}
        onSelectPanel={setTab}
        onRestoreAutosave={async () => {
          try {
            const which = recoveryRestoreUntitled ? "untitled" : undefined;
            setRecoveryRestoreUntitled(false);
            const nextState = await appInvoke<ProjectStateResponse>("project_restore_autosave", {
              which,
            });
            applyProjectState(nextState);
            await refreshProject();
          } catch (restoreError: unknown) {
            setError(String(restoreError));
          }
        }}
        onRestorePoint={async (snapshotPath) => {
          try {
            const nextState = await appInvoke<ProjectStateResponse>(
              "project_restore_recovery_point_to_disk",
              { snapshot_path: snapshotPath }
            );
            applyProjectState(nextState);
            await refreshProject();
          } catch (restoreError: unknown) {
            setError(String(restoreError));
          }
        }}
        onDismissRecovery={() => setRecoveryOpen(false)}
        onCloseAbout={() => setAboutOpen(false)}
        onCloseHelp={() => setHelpOpen(false)}
        onNavigateToHelpId={(next) => {
          setHelpId(next);
          setHelpOpen(true);
        }}
      />
    </div>
  );
}
