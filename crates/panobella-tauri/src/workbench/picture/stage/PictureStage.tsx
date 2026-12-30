/** The panorama in the middle of the window, live. It stays mounted while the
 * modes change, so changing them costs nothing. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { PeCanvas } from "../../panoramaEditor/PeCanvas";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { useRenderExtras } from "../../panoramaEditor/useRenderExtras";
import type { PeEngine, StageFraming } from "../../renderer/PeEngine";
import { outlineOf, PhotoMarks, type PhotoMarksHandle } from "../photos/PhotoMarks";
import { usePictureState } from "../pictureState";
import { loadPhotoThumb } from "../strip/usePhotoThumb";
import { CropFrame, type CropFrameHandle } from "./CropFrame";
import type { LiveTone } from "./liveTone";
import type { StageIdle } from "./StageIdle";
import type { Framing } from "./useFraming";
import { useGridGaps } from "./useGridGaps";
import { useViewState } from "./viewState";

const OVERLAY = {
  plain: true,
  showGrid: false,
  gridDensity: 4,
  showHorizon: false,
  showMarkers: false,
  showOutlines: false,
  showCropRect: false,
  lineMode: "none",
  showControlPoints: false,
} as const;

export function PictureStage(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine | null;
  onEngine: (engine: PeEngine | null) => void;
  framing: StageFraming;
  /** Frame: the crop has handles and the picture turns under the pointer. */
  editable: boolean;
  /** Photos: outlines and numbers, and photos can be selected and moved. */
  photosTool?: { onPick: (id: number | null, add: boolean) => void } | null;
  /** Hides everything outside the crop (Export). */
  cropOnly: boolean;
  /** The crop has no handles, but its surroundings are dark as in Frame. */
  dimmed?: boolean;
  /** The photos have valid places, so the engine may render the result. */
  placed: boolean;
  selected: ReadonlySet<number>;
  commits: EditorCommits;
  framingActions: Framing;
  idle: StageIdle;
  tone: LiveTone;
  /** What a mode puts over the picture. */
  children?: React.ReactNode;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { commits, framingActions, idle, onEngine, photosTool, selected } = props;
  const extras = useRenderExtras(props.projectState);
  const { project: shown } = props.projectState;
  const hiddenPaths = useViewState((state) => state.hidden);
  const editingCrop = usePictureState((state) => state.editingCrop);
  const cropEditable = props.editable && editingCrop;
  const hidden = React.useMemo(() => {
    if (props.cropOnly || hiddenPaths.size === 0) return null;
    const ids = shown.images.flatMap(({ id, image }) => (hiddenPaths.has(image.path) ? [id] : []));
    return ids.length > 0 ? new Set(ids) : null;
  }, [hiddenPaths, props.cropOnly, shown.images]);
  const borders = useViewState((state) => state.borders) && props.placed && !props.cropOnly;
  const gridMissing = useGridGaps(props.projectState, borders);
  const { grid_enabled, grid_density, horizon_enabled } = shown.editor_ui.overlays;
  const lines = props.placed && !props.cropOnly;
  const overlay = React.useMemo(
    () => ({
      ...OVERLAY,
      showGrid: lines && grid_enabled,
      gridDensity: grid_density,
      showHorizon: lines && horizon_enabled,
      showOutlines: borders,
      gridMissing,
    }),
    [borders, gridMissing, grid_density, grid_enabled, horizon_enabled, lines],
  );
  const cropRef = React.useRef<CropFrameHandle | null>(null);
  const marksRef = React.useRef<PhotoMarksHandle | null>(null);
  const outlineRef = React.useRef<SVGPathElement | null>(null);
  const zoomRef = React.useRef<HTMLButtonElement | null>(null);
  const zoomShown = React.useRef("");

  const drawn = React.useCallback(
    (engine: PeEngine) => {
      cropRef.current?.place(engine);
      marksRef.current?.place(engine);
      outlineRef.current?.setAttribute("d", outlineOf(engine, selected));
      const { zoom, panU, panV } = engine.viewModel;
      const moved = zoom > 1.001 || Math.abs(panU) > 1e-4 || Math.abs(panV) > 1e-4;
      const text = moved
        ? (Math.round(zoom * 100) / 100).toLocaleString(locale === "pseudo" ? "en" : locale, {
            style: "percent",
          })
        : "";
      const button = zoomRef.current;
      if (button && text !== zoomShown.current) {
        zoomShown.current = text;
        button.hidden = !moved;
        button.lastElementChild!.textContent = text;
      }
      idle.drawn(engine);
    },
    [idle, locale, selected],
  );

  // A new selection has to be drawn even when nothing else changes.
  React.useEffect(() => {
    props.engine?.selectPhotos(selected);
  }, [props.engine, selected]);

  React.useEffect(() => () => idle.stop(), [idle]);

  // Without WebGL no texture tells the size of a photo; the crop needs it.
  const { engine, projectState } = props;
  const { images } = projectState.project;
  React.useEffect(() => {
    if (!engine || engine.renderer) return;
    let active = true;
    for (const { id, image } of images) {
      void loadPhotoThumb(image.path, id).then((thumb) => {
        if (active && thumb) engine.learnSize(id, thumb.width, thumb.height);
      });
    }
    return () => {
      active = false;
    };
  }, [engine, images]);

  return (
    <div
      className="pw-stage"
      role="group"
      aria-label={tr("Panorama")}
      data-croponly={props.cropOnly ? "" : undefined}
    >
      <PeCanvas
        projectState={props.projectState}
        extras={extras}
        // Under a hidden photo the next one shows, not the hole it leaves.
        displayMode={hidden ? "warped" : "blended"}
        exposureScale={1}
        hiddenImageIds={hidden}
        tool={props.editable ? "frame" : photosTool ? "photos" : "look"}
        overlay={overlay}
        cropEditable={cropEditable}
        framing={props.framing}
        engineFrames={props.placed && !hidden}
        connectDraft={props.tone.connect}
        onStageDraw={drawn}
        engineRef={onEngine}
        onPoseCommit={() => {}}
        onPhotoPick={photosTool?.onPick}
        onPhotosMoved={framingActions.photos}
        onGlobalRotationCommit={framingActions.turn}
        onCropCommit={framingActions.crop}
        onRectHfovCommit={(hfov) => void commits.rectHfov(hfov)}
      >
        {props.children}
      </PeCanvas>
      <CropFrame
        engine={props.engine}
        editable={cropEditable}
        dimmed={props.dimmed}
        onCommit={framingActions.crop}
        handleRef={cropRef}
      />
      {photosTool ? (
        <PhotoMarks
          photos={images}
          selected={selected}
          engine={engine}
          onPick={photosTool.onPick}
          handleRef={marksRef}
        />
      ) : (
        <svg className="pw-outline" aria-hidden="true">
          <path ref={outlineRef} />
        </svg>
      )}
      <button
        ref={zoomRef}
        type="button"
        hidden
        className="pw-btn pw-zoom"
        onClick={() => props.engine?.resetView()}
      >
        <span>{tr("Whole picture")}</span>
        <small />
      </button>
    </div>
  );
}
