import React from "react";
import { useAppStore } from "../../app/store";
import type { PlanarSuggestion, RecoveryPointResponse } from "../../app/types";
import type { CommandActions } from "../../commands/types";
import { BatchBuilderWizard } from "../../components/batch/BatchBuilderWizard";
import type { HelpId } from "../../help/registry";
import { helpIdForTab } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import { useTr } from "../../i18n";
import { clampCpTableHeightPx, type WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { fileName } from "../../lib/tabShared";
import type { UiMode, UiModeTabId } from "../../uiMode";
import { AboutDialog } from "../dialogs/AboutDialog";
import { AuraDialogsLayer } from "../dialogs/AuraToolsDialogs";
import { CameraDatabaseDialog } from "../dialogs/CameraDatabaseDialog";
import { LensDatabaseDialog } from "../dialogs/LensDatabaseDialog";
import { ControlPointsTableDock } from "../docks/ControlPointsTableDock";
import { DetailViewerWindow } from "../panoramaEditor/DetailViewerWindow";
import { PanoramaEditorWindow } from "../panoramaEditor/PanoramaEditorWindow";
import { PtWindow } from "../widgets/PtWindow";
import { HelpWindow } from "./HelpWindow";
import { MainToolbar } from "./MainToolbar";
import { PtMenuBar } from "./MenuBar";
import type { PtMenuItem } from "./menuTree";
import { PanelHost } from "./PanelHost";
import type { PtPanelState } from "./panels";
import { PlanarSuggestionBanner } from "./PlanarSuggestionBanner";
import { RecipesWindow } from "./RecipesWindow";
import { RecoveryWindow } from "./RecoveryWindow";
import { SidebarNav } from "./SidebarNav";
import {
  closePtWindow,
  focusPtWindow,
  movePtWindow,
  nextTopZ,
  resizePtWindow,
} from "./windowsSlice";

export type MainShellProps = {
  sourceImagesView: "list" | "thumbnails";
  tr: (key: string, vars?: I18nVars) => string;
  /** In-window menu bar is rendered only where no native menu bar exists. */
  showInWindowMenuBar: boolean;
  menuBridge: {
    run: (commandId: string) => void;
    isEntryDisabled: (entry: PtMenuItem) => boolean;
    formatAccel: (accel: string) => string;
  };
  enabledById: Record<string, boolean>;
  commandActions: CommandActions;
  error: string | null;
  /** PlanarMosaic suggestion banner state (null = hidden). */
  planarSuggestion: PlanarSuggestion | null;
  planarSuggestionMessage: string;
  onDismissPlanarSuggestion: () => void;
  onSwitchToPlanarMosaic: () => void;
  tab: UiModeTabId;
  panels: PtPanelState[];
  uiMode: UiMode;
  layout: WorkspaceLayoutV2;
  recoveryOpen: boolean;
  aboutOpen: boolean;
  helpOpen: boolean;
  helpId: HelpId | null;
  recoveryPoints: RecoveryPointResponse[];
  helpLabel: (topic: string) => string;
  launchContextRestoredSession: boolean;
  /** The recovery dialog was raised because the *untitled*
   * session's autosave exists — "Restore autosave" must restore that one,
   * not the open project's own autosave. */
  recoveryRestoreUntitled: boolean;
  onSetUiMode: (mode: UiMode) => void;
  onSelectPanel: (id: UiModeTabId) => void;
  onRestoreAutosave: () => Promise<void>;
  onRestorePoint: (snapshotPath: string) => Promise<void>;
  onDismissRecovery: () => void;
  onCloseAbout: () => void;
  onCloseHelp: () => void;
  onNavigateToHelpId: (helpId: HelpId) => void;
};

/** Fixed (non-persisted) frames for the transient utility windows. */
const HELP_FRAME = { x: 80, y: 40, width: 640, height: 480 };
const RECOVERY_FRAME = { x: 140, y: 120, width: 520, height: 320 };
const ABOUT_FRAME = { x: 260, y: 120, width: 380, height: 460 };
const LENSDB_FRAME = { x: 120, y: 90, width: 420, height: 420 };
const CAMERADB_FRAME = { x: 160, y: 110, width: 460, height: 380 };
const RECIPES_FRAME = { x: 160, y: 110, width: 560, height: 480 };
/** The Batch Builder wizard (2-step window proportions). */
const BATCHBUILDER_WIZARD_FRAME = { x: 120, y: 80, width: 740, height: 580 };

export function MainShell(props: MainShellProps) {
  const tr = useTr();
  const setLayout = useAppStore((store) => store.setLayout);
  const lensDatabaseOpen = useAppStore((store) => store.lensDatabaseOpen);
  const setLensDatabaseOpen = useAppStore((store) => store.setLensDatabaseOpen);
  const cameraDatabaseOpen = useAppStore((store) => store.cameraDatabaseOpen);
  const setCameraDatabaseOpen = useAppStore((store) => store.setCameraDatabaseOpen);
  const batchBuilderWizardOpen = useAppStore((store) => store.batchBuilderWizardOpen);
  const setBatchBuilderWizardOpen = useAppStore((store) => store.setBatchBuilderWizardOpen);
  const recipesOpen = useAppStore((store) => store.recipesOpen);
  const setRecipesOpen = useAppStore((store) => store.setRecipesOpen);
  const topZ = nextTopZ(props.layout.windows);
  const mainRef = React.useRef<HTMLDivElement | null>(null);
  // Raise counter for the fixed-frame utility windows (not persisted).
  const [utilityZ, setUtilityZ] = React.useState(60);

  // Switching panels replaces the content; keep leftover scroll from the
  // previous panel from carrying over.
  React.useEffect(() => {
    if (mainRef.current) {
      mainRef.current.scrollTop = 0;
    }
  }, [props.tab]);

  const updateWindows = React.useCallback(
    (update: (layout: WorkspaceLayoutV2) => WorkspaceLayoutV2) => setLayout(update),
    [setLayout],
  );

  const focusWindow = (id: "panorama_editor" | "detail_viewer") =>
    updateWindows((layout) => ({ ...layout, windows: focusPtWindow(layout.windows, id) }));
  const moveWindow = (id: "panorama_editor" | "detail_viewer", x: number, y: number) =>
    updateWindows((layout) => ({ ...layout, windows: movePtWindow(layout.windows, id, x, y) }));
  const resizeWindow = (id: "panorama_editor" | "detail_viewer", width: number, height: number) =>
    updateWindows((layout) => ({
      ...layout,
      windows: resizePtWindow(layout.windows, id, width, height),
    }));
  const closeWindow = (id: "panorama_editor" | "detail_viewer") =>
    updateWindows((layout) => ({ ...layout, windows: closePtWindow(layout.windows, id) }));

  const raiseUtility = () => setUtilityZ((z) => z + 1);

  const startCpTableResize = (event: React.MouseEvent) => {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = props.layout.cp_table.height_px;
    const onMove = (moveEvent: MouseEvent) => {
      const delta = startY - moveEvent.clientY;
      setLayout((prev) => ({
        ...prev,
        cp_table: { ...prev.cp_table, height_px: clampCpTableHeightPx(startHeight + delta) },
      }));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  const openWindows = (["panorama_editor", "detail_viewer"] as const)
    .map((id) => ({ id, frame: props.layout.windows[id] }))
    .filter((window) => window.frame.open)
    .sort((a, b) => a.frame.z - b.frame.z);

  /** Real window content; keyed so unmount clears renderer state. */
  const windowContent = (id: "panorama_editor" | "detail_viewer") =>
    id === "panorama_editor" ? <PanoramaEditorWindow /> : <DetailViewerWindow />;

  return (
    <div className="pt-root">
      {props.showInWindowMenuBar ? (
        <PtMenuBar
          run={props.menuBridge.run}
          isEntryDisabled={props.menuBridge.isEntryDisabled}
          formatAccel={props.menuBridge.formatAccel}
        />
      ) : null}

      <MainToolbar
        tr={props.tr}
        enabled={props.enabledById}
        sourceImagesView={props.sourceImagesView}
        panoramaEditorOpen={props.layout.windows.panorama_editor.open}
        onRun={props.menuBridge.run}
      />

      <div className="pt-shell-body">
        {props.layout.sidebar.visible ? (
          <SidebarNav
            panels={props.panels}
            activeTab={props.tab}
            uiMode={props.uiMode}
            onSelect={props.onSelectPanel}
            onSetUiMode={props.onSetUiMode}
            onCollapse={() =>
              setLayout((prev) => ({ ...prev, sidebar: { ...prev.sidebar, visible: false } }))
            }
          />
        ) : (
          <button
            type="button"
            className="pt-collapse-btn self-start"
            aria-label={tr("Show sidebar")}
            title={tr("Show sidebar")}
            onClick={() =>
              setLayout((prev) => ({ ...prev, sidebar: { ...prev.sidebar, visible: true } }))
            }
          >
            »
          </button>
        )}

        <div className="pt-main">
          {props.planarSuggestion ? (
            <PlanarSuggestionBanner
              suggestion={props.planarSuggestion}
              message={props.planarSuggestionMessage}
              onDismiss={props.onDismissPlanarSuggestion}
              onSwitchToPlanarMosaic={props.onSwitchToPlanarMosaic}
            />
          ) : null}
          {props.error ? <pre className="pt-prose-error">{props.error}</pre> : null}

          <div ref={mainRef} className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <PanelHost
              tab={props.tab}
              commandActions={props.commandActions}
              helpLabel={props.helpLabel}
              onOpenHelp={props.commandActions.help_open}
            />

            {props.layout.cp_table.open ? (
              <div
                className="flex flex-none flex-col border-t border-[var(--pt-separator)]"
                // Dock height is a persisted user-resizable pixel value; inline
                // style is the only way to express it (allowlisted like the
                // PtWindow geometry in refactorGuardrails.test.ts).
                style={{ height: clampCpTableHeightPx(props.layout.cp_table.height_px) }}
                data-testid="cp-table-dock"
                role="region"
                aria-label={tr("Control Points Table")}
              >
                <div
                  className="h-1 cursor-row-resize bg-transparent"
                  role="separator"
                  aria-label={tr("Resize Control Points Table")}
                  onMouseDown={startCpTableResize}
                />
                {/** The real content (filters + CP rows), fed by
                 * `cp_list`; live with CP edits via the project state. */}
                <ControlPointsTableDock
                  onOpenHelp={() => props.commandActions.help_open(helpIdForTab("control_points"))}
                />
              </div>
            ) : null}
          </div>

          {/* Floating PtWindow layer (PE/DV frames + transient windows). */}
          <div className="pt-window-layer">
            {/* The Tools ▸ AuraStitch dialog hosts (Job History,
                Diagnostics, External Tools, Hooks, Plugins & Adapters, Cache,
                Fix Output Metadata). */}
            <AuraDialogsLayer />

            {openWindows.map(({ id, frame }) => (
              <PtWindow
                key={id}
                id={id}
                title={id === "panorama_editor" ? tr("Panorama Editor") : tr("Detail Viewer")}
                frame={frame}
                topZ={topZ}
                onFocus={() => focusWindow(id)}
                onClose={() => closeWindow(id)}
                onMove={(x, y) => moveWindow(id, x, y)}
                onResize={(width, height) => resizeWindow(id, width, height)}
              >
                {windowContent(id)}
              </PtWindow>
            ))}

            {props.helpOpen ? (
              <HelpWindow
                helpId={props.helpId}
                frame={{ ...HELP_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={props.onCloseHelp}
                onMove={() => {}}
                onResize={() => {}}
                onNavigateToHelpId={props.onNavigateToHelpId}
              />
            ) : null}

            {props.recoveryOpen ? (
              <RecoveryWindow
                recoveryPoints={props.recoveryPoints}
                fileName={fileName}
                frame={{ ...RECOVERY_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={props.onDismissRecovery}
                onMove={() => {}}
                onResize={() => {}}
                restoreUntitled={props.recoveryRestoreUntitled}
                onRestoreAutosave={() => {
                  void props.onRestoreAutosave();
                }}
                onRestorePoint={(snapshotPath) => {
                  void props.onRestorePoint(snapshotPath);
                }}
                tr={props.tr}
              />
            ) : null}

            {props.aboutOpen ? (
              <AboutDialog
                frame={{ ...ABOUT_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={props.onCloseAbout}
                onMove={() => {}}
                onResize={() => {}}
              />
            ) : null}

            {lensDatabaseOpen ? (
              <LensDatabaseDialog
                frame={{ ...LENSDB_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={() => setLensDatabaseOpen(false)}
                onMove={() => {}}
                onResize={() => {}}
              />
            ) : null}

            {cameraDatabaseOpen ? (
              <CameraDatabaseDialog
                frame={{ ...CAMERADB_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={() => setCameraDatabaseOpen(false)}
                onMove={() => {}}
                onResize={() => {}}
              />
            ) : null}

            {recipesOpen ? (
              <RecipesWindow
                frame={{ ...RECIPES_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={() => setRecipesOpen(false)}
                onMove={() => {}}
                onResize={() => {}}
              />
            ) : null}

            {batchBuilderWizardOpen ? (
              // Tools ▸ Batch Builder… opens the 2-step wizard
              // window (detect panoramas → generate projects).
              <PtWindow
                id="batch_builder_wizard"
                title={tr("Batch Builder")}
                frame={{ ...BATCHBUILDER_WIZARD_FRAME, z: utilityZ, open: true }}
                topZ={utilityZ}
                onFocus={raiseUtility}
                onClose={() => setBatchBuilderWizardOpen(false)}
                onMove={() => {}}
                onResize={() => {}}
              >
                <BatchBuilderWizard
                  onOpenBatchStitcher={() => props.commandActions.batch_stitcher_open()}
                />
              </PtWindow>
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
