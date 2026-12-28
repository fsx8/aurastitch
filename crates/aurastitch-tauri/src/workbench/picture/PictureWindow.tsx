/** The main window built around the picture: a bar, the live panorama, the
 * photos below it and one column with the settings of what is being done. */

import React from "react";
import { useAppStore, useAppStoreApi } from "../../app/store";
import type { CommandActions } from "../../commands/types";
import { helpIdForTab } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import type { WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { pathBaseName } from "../../lib/paths";
import { PanoramaEditorWindow } from "../panoramaEditor/PanoramaEditorWindow";
import { useEditorCommits } from "../panoramaEditor/useEditorCommits";
import type { PeEngine, StageFraming } from "../renderer/PeEngine";
import { CpTableRow } from "../shell/CpTableRow";
import { WindowLayer, type WindowLayerState } from "../shell/WindowLayer";
import { FrameColumn } from "./frame/FrameColumn";
import { BackIcon, ChevronIcon, FolderIcon, WarnIcon } from "./icons";
import { LegacyColumn } from "./LegacyColumn";
import { PictureBar } from "./PictureBar";
import { usePictureState } from "./pictureState";
import { rememberPicture } from "./recentPictures";
import { FRAME_GROUPS, GROUPS, openPanel } from "./registry";
import { usePictureKeys } from "./shell/usePictureKeys";
import { LoosePhotos } from "./stage/LoosePhotos";
import { drawMiniatures } from "./stage/miniatures";
import { PictureStage } from "./stage/PictureStage";
import { StageIdle } from "./stage/StageIdle";
import { fitOfCrop, sameCrop, useFraming } from "./stage/useFraming";
import { useRefit } from "./stage/useRefit";
import { evenInsets } from "./stage/viewport";
import { StartScreen } from "./StartScreen";
import { alignmentStatus } from "./status/alignmentStatus";
import { AlignProgress } from "./status/AlignProgress";
import { StatusLine } from "./status/StatusLine";
import { PhotoStrip } from "./strip/PhotoStrip";
import "./picture.css";

const NOTHING: ReadonlySet<number> = new Set();
const FRAME_VIEW: StageFraming = { show: "crop", insets: evenInsets(46) };
const EXPORT_VIEW: StageFraming = { show: "crop", insets: evenInsets(40) };
const WIDE_VIEW: StageFraming = { show: "surroundings", insets: evenInsets(34) };

export function PictureWindow(props: {
  tr: (key: string, vars?: I18nVars) => string;
  commandActions: CommandActions;
  enabledById: Record<string, boolean>;
  layout: WorkspaceLayoutV2;
  windows: WindowLayerState;
  align: () => void;
  cancelAlign: () => void;
  openProject: (path: string) => Promise<unknown> | unknown;
  helpLabel: (topic: string) => string;
  planarMessage: string | null;
  onDismissPlanar: () => void;
  onSwitchToPlanar: () => void;
}) {
  const { tr, commandActions, layout } = props;
  const store = useAppStoreApi();
  const projectState = useAppStore((state) => state.projectState);
  const error = useAppStore((state) => state.error);
  const setError = useAppStore((state) => state.setError);
  const selected = useAppStore((state) => state.selectedImageIds);
  const dropActive = useAppStore((state) => state.dropActive);
  const mode = usePictureState((state) => state.mode);
  const group = usePictureState((state) => state.group);
  const legacyTab = usePictureState((state) => state.legacyTab);
  const run = usePictureState((state) => state.run);
  const { setMode, openGroup, closeGroup, setLegacyTab } = usePictureState.getState();

  const commits = useEditorCommits();
  const [engine, setEngine] = React.useState<PeEngine | null>(null);
  const [idle] = React.useState(() => new StageIdle());
  const framing = useFraming(engine, commits);

  const status = React.useMemo(() => alignmentStatus(projectState), [projectState]);
  const photos = projectState?.project.images ?? [];
  const empty = photos.length === 0;
  const busy = run.phase !== "idle";
  const placed = status.placed > 0;
  const unplaced = React.useMemo(
    () => new Set(status.unplaced.map((photo) => photo.id)),
    [status.unplaced],
  );

  const refit = useRefit({ engine, idle, framing, placed });

  // The menu's Panorama Editor is the Seams mode here.
  const editorOpen = layout.windows.panorama_editor.open;
  const editorSeen = React.useRef(editorOpen);
  React.useEffect(() => {
    if (editorSeen.current === editorOpen) return;
    editorSeen.current = editorOpen;
    setMode("seams");
  }, [editorOpen, setMode]);

  // Where the crop came from is not in the project: look at it once.
  React.useEffect(
    () =>
      idle.subscribe((resting) => {
        const crop = resting.cropOrCanvas;
        const kept = usePictureState.getState().cropFit;
        if (resting.scene.drawable().length === 0 || !resting.sizesKnown) return;
        if (kept && sameCrop(kept.crop, crop)) return;
        usePictureState
          .getState()
          .setCropFit({ fit: fitOfCrop(resting.scene, crop), crop: { ...crop } });
      }),
    [idle],
  );

  // A picture of the project for the start screen.
  const path = projectState?.project_path ?? null;
  const pictured = Boolean(path) && status.current;
  React.useEffect(() => {
    if (!path || !pictured) return;
    return idle.subscribe((resting) => {
      if (!resting.renderer) return;
      const canvas = document.createElement("canvas");
      canvas.width = 400;
      canvas.height = 160;
      drawMiniatures(resting, [{ target: canvas, projection: null }]);
      const url = canvas.toDataURL("image/jpeg", 0.8);
      if (url.startsWith("data:image/")) {
        rememberPicture({ path, url, photos: status.included });
      }
    });
  }, [idle, path, pictured, status.included]);

  // Focus goes back to what opened a group.
  const opener = React.useRef<HTMLElement | null>(null);
  const backRef = React.useRef<HTMLButtonElement | null>(null);
  const lastGroup = React.useRef(group);
  React.useEffect(() => {
    if (lastGroup.current === group) return;
    const closed = group === null;
    lastGroup.current = group;
    if (closed) {
      const target = opener.current;
      opener.current = null;
      if (target?.isConnected) target.focus();
      else if (target?.dataset.group) {
        document.querySelector<HTMLElement>(`[data-group="${target.dataset.group}"]`)?.focus();
      }
    } else backRef.current?.focus();
  }, [group]);
  const open = (id: keyof typeof GROUPS) => {
    if (document.activeElement instanceof HTMLElement) opener.current = document.activeElement;
    openGroup(id);
  };
  const toggleExport = () => {
    if (group === "export") closeGroup();
    else open("export");
  };

  usePictureKeys({
    engine,
    open: !empty || group !== null,
    busy,
    onExport: () => {
      if (!empty) toggleExport();
    },
    onCancel: props.cancelAlign,
    onDeselect: () => {
      if (store.getState().selectedImageIds.size === 0) return false;
      store.getState().setSelectedImageIds(new Set());
      return true;
    },
  });

  const addPhotos = () => void commandActions.images_add_dialog();
  const { panels, open: panel } = openPanel(mode, group, legacyTab);
  const seams = mode === "seams" && group === null && !busy && !empty;
  const frame = mode === "frame" && group === null;
  const view = group === "export" ? EXPORT_VIEW : frame ? FRAME_VIEW : WIDE_VIEW;
  const title = path
    ? pathBaseName(path).replace(/(\.aurastitch)?\.json$/i, "")
    : tr("New panorama");

  const column =
    (empty && group === null) || busy || seams || !projectState ? null : (
      <aside className="pw-column" aria-label={tr("Settings")} data-wide={panel ? "" : undefined}>
        {group ? (
          <div className="pw-column-head">
            <button
              ref={backRef}
              type="button"
              className="pw-icon"
              aria-label={tr("Back")}
              title={tr("Back")}
              onClick={closeGroup}
            >
              <BackIcon />
            </button>
            <h2>{tr(GROUPS[group].title)}</h2>
          </div>
        ) : null}
        {panel ? (
          <LegacyColumn
            panels={panels}
            open={panel}
            commandActions={commandActions}
            helpLabel={props.helpLabel}
            onOpen={setLegacyTab}
          />
        ) : (
          <div className="pw-scroll">
            <FrameColumn
              projectState={projectState}
              engine={engine}
              framing={framing}
              idle={idle}
              disabled={!placed}
            />
            <nav className="pw-sec pw-rows" aria-label={tr("More settings")}>
              {FRAME_GROUPS.map((id) => {
                const { icon: Icon, title: name } = GROUPS[id];
                return (
                  <button key={id} type="button" data-group={id} onClick={() => open(id)}>
                    {Icon ? <Icon /> : null}
                    <span>{tr(name)}</span>
                    <ChevronIcon />
                  </button>
                );
              })}
            </nav>
          </div>
        )}
      </aside>
    );

  return (
    <div className="pw-root" data-testid="picture-window">
      {empty ? (
        <header className="pw-bar">
          <strong>AuraStitch</strong>
          <span className="pw-grow" />
          <button
            type="button"
            className="pw-btn pw-quiet"
            onClick={() => commandActions.batch_builder_open()}
          >
            <FolderIcon />
            {tr("Stitch a folder")}
          </button>
        </header>
      ) : (
        <PictureBar
          title={title}
          photos={photos.length}
          mode={mode}
          busy={busy}
          canUndo={props.enabledById["edit.undo"] ?? false}
          canRedo={props.enabledById["edit.redo"] ?? false}
          exporting={group === "export"}
          canExport={status.included > 0}
          onMode={setMode}
          onUndo={() => void commandActions.undo()}
          onRedo={() => void commandActions.redo()}
          onExport={toggleExport}
          onCancel={props.cancelAlign}
        />
      )}
      <div className="pw-body">
        <main className="pw-main">
          {props.planarMessage ? (
            <div className="pw-notice" role="status">
              <span>{props.planarMessage}</span>
              <button type="button" className="pw-btn" onClick={props.onSwitchToPlanar}>
                {tr("Switch to PlanarMosaic")}
              </button>
              <button type="button" className="pw-btn pw-quiet" onClick={props.onDismissPlanar}>
                {tr("Dismiss")}
              </button>
            </div>
          ) : null}
          {error ? (
            <div className="pw-notice" data-error="" role="alert">
              <i className="pw-tick">
                <WarnIcon />
              </i>
              <span>{error}</span>
              <button type="button" className="pw-btn pw-quiet" onClick={() => setError(null)}>
                {tr("Dismiss")}
              </button>
            </div>
          ) : null}
          {empty ? (
            <StartScreen
              recent={projectState?.recent_projects ?? []}
              onChoose={addPhotos}
              onOpen={(recent) => void props.openProject(recent)}
            />
          ) : seams ? (
            <div className="pw-editor">
              <PanoramaEditorWindow />
            </div>
          ) : projectState ? (
            <div className="pw-stagebox">
              <PictureStage
                projectState={projectState}
                engine={engine}
                onEngine={setEngine}
                framing={view}
                editable={frame && placed && !busy}
                cropOnly={group === "export"}
                placed={status.current && !busy}
                selected={group === "export" ? NOTHING : selected}
                commits={commits}
                framingActions={framing}
                idle={idle}
              />
              <LoosePhotos photos={photos.filter((photo) => photo.enabled)} shown={!placed} />
              {busy ? <AlignProgress run={run} count={status.included} /> : null}
              {dropActive ? <div className="pw-dropping">{tr("Drop to add photos")}</div> : null}
            </div>
          ) : null}
          {empty ? null : (
            <footer className="pw-strip">
              <PhotoStrip
                photos={photos}
                unplaced={unplaced}
                busy={busy}
                commits={commits}
                onBeforeInclude={refit.expect}
                onAdd={addPhotos}
                onRemoveSelected={() => void commandActions.images_remove_selected()}
              />
              <StatusLine
                status={status}
                busy={busy}
                failure={run.failure}
                onAlign={props.align}
                onShowPoints={() => setMode("points")}
              />
            </footer>
          )}
          {layout.cp_table.open ? (
            <CpTableRow
              height={layout.cp_table.height_px}
              onOpenHelp={() => commandActions.help_open(helpIdForTab("control_points"))}
            />
          ) : null}
        </main>
        {column}
        <WindowLayer
          {...props.windows}
          layout={layout}
          commandActions={commandActions}
          tr={tr}
          withoutPanoramaEditor
        />
      </div>
    </div>
  );
}
