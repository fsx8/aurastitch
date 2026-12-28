/** The floating windows over either main window: help, recovery, databases,
 * recipes, the tool dialogs and the detached editor windows. */

import React from "react";
import { useAppStore } from "../../app/store";
import type { RecoveryPointResponse } from "../../app/types";
import type { CommandActions } from "../../commands/types";
import { BatchBuilderWizard } from "../../components/batch/BatchBuilderWizard";
import type { HelpId } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import type { WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { fileName } from "../../lib/tabShared";
import { AboutDialog } from "../dialogs/AboutDialog";
import { CameraDatabaseDialog } from "../dialogs/CameraDatabaseDialog";
import { LensDatabaseDialog } from "../dialogs/LensDatabaseDialog";
import { PanobellaDialogsLayer } from "../dialogs/PanobellaToolsDialogs";
import { DetailViewerWindow } from "../panoramaEditor/DetailViewerWindow";
import { PanoramaEditorWindow } from "../panoramaEditor/PanoramaEditorWindow";
import { PtWindow } from "../widgets/PtWindow";
import { HelpWindow } from "./HelpWindow";
import { RecipesWindow } from "./RecipesWindow";
import { RecoveryWindow } from "./RecoveryWindow";
import {
  closePtWindow,
  focusPtWindow,
  movePtWindow,
  nextTopZ,
  resizePtWindow,
} from "./windowsSlice";

/** Which windows are open, and what they do. */
export type WindowLayerState = {
  recoveryOpen: boolean;
  aboutOpen: boolean;
  helpOpen: boolean;
  helpId: HelpId | null;
  recoveryPoints: RecoveryPointResponse[];
  /** The recovery dialog was raised because the *untitled*
   * session's autosave exists — "Restore autosave" must restore that one,
   * not the open project's own autosave. */
  recoveryRestoreUntitled: boolean;
  onRestoreAutosave: () => Promise<void>;
  onRestorePoint: (snapshotPath: string) => Promise<void>;
  onDismissRecovery: () => void;
  onCloseAbout: () => void;
  onCloseHelp: () => void;
  onNavigateToHelpId: (helpId: HelpId) => void;
};

export type WindowLayerProps = WindowLayerState & {
  layout: WorkspaceLayoutV2;
  commandActions: CommandActions;
  tr: (key: string, vars?: I18nVars) => string;
  /** The Picture window shows the Panorama Editor in its own place. */
  withoutPanoramaEditor?: boolean;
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

export function WindowLayer(props: WindowLayerProps) {
  const { tr } = props;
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
  // Raise counter for the fixed-frame utility windows (not persisted).
  const [utilityZ, setUtilityZ] = React.useState(60);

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

  const openWindows = (["panorama_editor", "detail_viewer"] as const)
    .map((id) => ({ id, frame: props.layout.windows[id] }))
    .filter(
      (window) =>
        window.frame.open && !(props.withoutPanoramaEditor && window.id === "panorama_editor"),
    )
    .sort((a, b) => a.frame.z - b.frame.z);

  /** Real window content; keyed so unmount clears renderer state. */
  const windowContent = (id: "panorama_editor" | "detail_viewer") =>
    id === "panorama_editor" ? <PanoramaEditorWindow /> : <DetailViewerWindow />;

  return (
    <div className="pt-window-layer">
      {/* The Tools ▸ Panobella dialog hosts (Job History,
          Diagnostics, External Tools, Hooks, Plugins & Adapters, Cache,
          Fix Output Metadata). */}
      <PanobellaDialogsLayer />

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
  );
}
