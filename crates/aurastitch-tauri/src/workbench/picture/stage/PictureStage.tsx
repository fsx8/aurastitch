/** The panorama in the middle of the window, live. It stays mounted while the
 * modes change, so changing them costs nothing. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { PeCanvas } from "../../panoramaEditor/PeCanvas";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { useRenderExtras } from "../../panoramaEditor/useRenderExtras";
import { borderToWorld, worldToStage } from "../../renderer/core/Renderer";
import type { PeEngine, StageFraming } from "../../renderer/PeEngine";
import { loadPhotoThumb } from "../strip/usePhotoThumb";
import { CropFrame, type CropFrameHandle } from "./CropFrame";
import type { StageIdle } from "./StageIdle";
import type { Framing } from "./useFraming";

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
  /** Hides everything outside the crop (Export). */
  cropOnly: boolean;
  /** The photos have valid places, so the engine may render the result. */
  placed: boolean;
  selected: ReadonlySet<number>;
  commits: EditorCommits;
  framingActions: Framing;
  idle: StageIdle;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { commits, framingActions, idle, onEngine, selected } = props;
  const extras = useRenderExtras(props.projectState);
  const cropRef = React.useRef<CropFrameHandle | null>(null);
  const outlineRef = React.useRef<SVGPathElement | null>(null);
  const zoomRef = React.useRef<HTMLButtonElement | null>(null);
  const zoomShown = React.useRef("");

  const drawn = React.useCallback(
    (engine: PeEngine) => {
      cropRef.current?.place(engine);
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
    props.engine?.renderer?.requestFrame();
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
        displayMode="blended"
        exposureScale={1}
        hiddenImageIds={null}
        tool={props.editable ? "frame" : "look"}
        overlay={OVERLAY}
        cropEditable={false}
        framing={props.framing}
        engineFrames={props.placed}
        onStageDraw={drawn}
        engineRef={onEngine}
        onPoseCommit={() => {}}
        onGlobalRotationCommit={framingActions.turn}
        onCropCommit={framingActions.crop}
        onRectHfovCommit={(hfov) => void commits.rectHfov(hfov)}
      />
      <CropFrame
        engine={props.engine}
        editable={props.editable}
        onCommit={framingActions.crop}
        handleRef={cropRef}
      />
      <svg className="pw-outline" aria-hidden="true">
        <path ref={outlineRef} />
      </svg>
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

/** The border of the selected photos as an SVG path in stage pixels. */
function outlineOf(engine: PeEngine, selected: ReadonlySet<number>): string {
  const canvas = engine.canvasElement;
  if (!canvas || selected.size === 0) return "";
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  const steps = 12;
  let path = "";
  for (const photo of engine.scene.drawable()) {
    if (!selected.has(photo.id)) continue;
    let last: number | null = null;
    for (let i = 0; i <= steps * 4; i += 1) {
      const t = (i % steps) / steps;
      const side = Math.floor(i / steps) % 4;
      const [fx, fy] = [
        [t, 0],
        [1, t],
        [1 - t, 1],
        [0, 1 - t],
      ][side];
      const world = borderToWorld(photo, fx, fy);
      const at = world && worldToStage(engine.scene, engine.viewModel, world);
      if (!at) {
        last = null;
        continue;
      }
      // A jump across the canvas is the seam behind the viewer, not a border.
      const joined = last !== null && Math.abs(at[0] - last) < engine.viewModel.scaleU / 2;
      path += `${joined ? "L" : "M"}${(at[0] * w).toFixed(1)} ${(at[1] * h).toFixed(1)}`;
      last = at[0];
    }
  }
  return path;
}
