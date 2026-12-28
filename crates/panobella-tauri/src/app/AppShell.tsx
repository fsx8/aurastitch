import React, { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import { CommandPalette } from "../components/CommandPalette";
import { DialogsOutlet, useDialogs } from "../components/dialogs/useDialogs";
import { parseJobResult } from "../components/job-center/parse";
import { ShortcutsDialog } from "../components/ShortcutsDialog";
import { useI18n, useTr } from "../i18n";
import { fileName } from "../lib/tabShared";
import { appSetWindowTitle, hasDesktopRuntime } from "../runtime";
import { useAppTheme } from "../theme";
import type { UiMode } from "../uiMode";
import { JobProgressDialog } from "../workbench/dialogs/JobProgressDialog";
import { PreferencesDialog } from "../workbench/dialogs/PreferencesDialog";
import { RecentProjectsDialog } from "../workbench/dialogs/RecentProjectsDialog";
import { usePtCommandBridge } from "../workbench/hooks/usePtCommandBridge";
import { PictureWindow } from "../workbench/picture/PictureWindow";
import { useOpening } from "../workbench/picture/shell/useOpening";
import { usePictureShell } from "../workbench/picture/shell/usePictureShell";
import { MainShell } from "../workbench/shell/MainShell";
import { buildPtPanels } from "../workbench/shell/panels";
import type { WindowLayerState } from "../workbench/shell/WindowLayer";
import { useAppBoot } from "./hooks/useAppBoot";
import { useAppCommandSystem } from "./hooks/useAppCommandSystem";
import { useAppShellEffects } from "./hooks/useAppShellEffects";
import { useJobEvents } from "./hooks/useJobEvents";
import { useLatestValue } from "./hooks/useLatestValue";
import { usePersistUiMode } from "./hooks/usePersistUiMode";
import { usePlanarSuggestion } from "./hooks/usePlanarSuggestion";
import { useProjectDropHandling } from "./hooks/useProjectDropHandling";
import { useProjectStateActions } from "./hooks/useProjectStateActions";
import { useProjectUiStatePersistence } from "./hooks/useProjectUiStatePersistence";
import { useRecentOpenActions } from "./hooks/useRecentOpenActions";
import { useRecoveryActions } from "./hooks/useRecoveryActions";
import { useUiModeGate, isSimpleModePanel } from "./hooks/useUiModeGate";
import { useWindowCloseGuards } from "./hooks/useWindowCloseGuards";
import { normalizePreferences } from "./preferences";
import { selectAppShellState } from "./selectors";
import { useStaleSolutionGate } from "./StaleSolutionGate";
import { useAppStore } from "./store";
import type { LaunchContextResponse, ProjectStateResponse } from "./types";

type AppShellProps = { launchContext?: LaunchContextResponse | null };

export function AppShell({ launchContext = null }: AppShellProps) {
  const { locale, setLocale } = useI18n();
  const tr = useTr();
  const dialogs = useDialogs();
  const { loadBatchListDetail, loadBatchListDetails, refreshMonitorPreviewStatus, refreshProject } =
    useProjectStateActions();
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
    setPanobellaDialogOpen,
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
  } = useAppStore(useShallow(selectAppShellState));

  const projectKey = state?.project_path ?? "untitled";
  const [preferencesOpen, setPreferencesOpen] = React.useState(false);
  const effectivePreferences = useMemo(
    () => normalizePreferences(prefsDraft ?? state?.preferences),
    [prefsDraft, state?.preferences],
  );

  // Unset follows the system.
  useAppTheme(effectivePreferences.theme, state !== null);

  const tabStorageKey = `panobella.tab.${projectKey}`;
  const uiMode = effectivePreferences.ui_mode;
  const helpLabel = React.useCallback((topic: string) => tr("Help: {topic}", { topic }), [tr]);
  const batchListPath = batchListDetails[0]?.path ?? null;
  const latestKnownOutput = useMemo(
    () => parseJobResult(selectedJobDetail?.result_json ?? null)?.outputPath ?? null,
    [selectedJobDetail?.result_json],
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

  // The new main window: alignment by itself, and where commands open panels.
  // Unknown until the preferences are read; `useOpening` covers that moment.
  const pictureOn = state !== null && !effectivePreferences.classic_window;
  const opening = useOpening(state !== null, pictureOn) && !error;
  const picture = usePictureShell({
    on: pictureOn,
    setTab,
    refreshProject,
    oldGateRef: staleGate.gateRef,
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
    [state?.project, tr, uiMode],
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
    setPanobellaDialogOpen,
    upsertJob,
    resetTransientUi,
    saveAsPath,
    setBatchListDetails,
    setTab: picture.openTab,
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
    staleGateRef: picture.gateRef,
    addPolicyRef: picture.addPolicyRef,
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
    [requestUiMode, tabRef, setTab],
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
    setTab: picture.openTab,
    setDropActive,
    addPolicyRef: picture.addPolicyRef,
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
  const projectLabel = state?.project_path ? fileName(state.project_path) : tr("Untitled project");
  const desiredTitle = `${state?.dirty ? "* " : ""}${projectLabel} — Panobella`;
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

  const { recoveryRestoreUntitled, ...recovery } = useRecoveryActions({
    state,
    applyProjectState,
    refreshProject,
    setRecoveryOpen,
    setError,
  });

  // The browser harness (and browser-mock) has no native menu bar; render the
  // in-window equivalent from the shared menu tree there.
  const showInWindowMenuBar =
    !hasDesktopRuntime() ||
    !!(globalThis as { __PANOBELLA_PROFILE__?: unknown }).__PANOBELLA_PROFILE__;

  const windows: WindowLayerState = {
    recoveryOpen,
    aboutOpen,
    helpOpen,
    helpId,
    recoveryPoints,
    recoveryRestoreUntitled,
    ...recovery,
    onDismissRecovery: () => setRecoveryOpen(false),
    onCloseAbout: () => setAboutOpen(false),
    onCloseHelp: () => setHelpOpen(false),
    onNavigateToHelpId: (next) => {
      setHelpId(next);
      setHelpOpen(true);
    },
  };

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
      <JobProgressDialog withoutAlign={pictureOn} />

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

      {opening ? (
        <div className="pw-root" />
      ) : pictureOn ? (
        <PictureWindow
          tr={tr}
          commandActions={commandActions}
          enabledById={enabledById}
          layout={layout}
          windows={windows}
          align={picture.align}
          alignFresh={picture.alignFresh}
          cancelAlign={picture.cancelAlign}
          openProject={openProjectByPath}
          helpLabel={helpLabel}
          planarMessage={planarSuggestion.suggestion ? planarSuggestion.bannerMessage : null}
          onDismissPlanar={planarSuggestion.dismiss}
          onSwitchToPlanar={() => void planarSuggestion.switchToPlanarMosaic()}
        />
      ) : (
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
          windows={windows}
          helpLabel={helpLabel}
          onSetUiMode={(mode) => void applyUiMode(mode)}
          onSelectPanel={setTab}
        />
      )}
    </div>
  );
}
