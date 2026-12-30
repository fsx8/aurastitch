/** Projection, horizon and crop: what the controls of Frame and the drags on
 * the picture do to the project. */

import React from "react";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { Scene } from "../../renderer/core/Scene";
import { projectionWireValue } from "../../renderer/interop";
import type { ProjectionId } from "../../renderer/math/projections";
import type { CropRect, PeEngine, PhotoPose } from "../../renderer/PeEngine";
import { type CropFit, usePictureState } from "../pictureState";
import { cleanCrop } from "./cleanCrop";
import { shapeCrop } from "./cropDrag";
import { photoBounds, pixelsPerRadian, planProjection } from "./scenery";
import type { Rect } from "./viewport";

/** While the picture turns, the crop follows only as long as that is quick. */
const LIVE_BUDGET_MS = 6;

type Command = [command: string, args: Record<string, unknown>];

export type Framing = {
  turn: (yaw: number, pitch: number, roll: number) => Promise<void>;
  crop: (rect: CropRect | null) => Promise<void>;
  /** New places for photos; the crop keeps its choice in the same step. */
  photos: (poses: PhotoPose[]) => Promise<void>;
  setFit: (fit: CropFit) => void;
  setShape: (shape: number | null) => void;
  setProjection: (projection: ProjectionId) => void;
  setCompression: (value: number) => Promise<void>;
  /** Makes the crop, and the canvas if asked, for the photos as they are now.
   * It is undone together with the step after `before`. */
  refit: (
    fit: Exclude<CropFit, "free">,
    canvas: boolean,
    before: { undo_len: number; redo_len: number },
  ) => void;
};

/** The crop that a choice gives for these photos. */
export function cropFor(
  scene: Scene,
  fit: Exclude<CropFit, "free">,
  shape: number | null,
  columns?: number,
): Rect | null {
  if (fit === "clean") return cleanCrop(scene, shape, columns);
  const bounds = photoBounds(scene);
  if (!bounds) return null;
  const base = { width: scene.view.baseW, height: scene.view.baseH };
  if (shape !== null) return shapeCrop(bounds, shape, base);
  const x = Math.floor(bounds.x);
  const y = Math.floor(bounds.y);
  return {
    x,
    y,
    width: Math.min(base.width, Math.ceil(bounds.x + bounds.width)) - x,
    height: Math.min(base.height, Math.ceil(bounds.y + bounds.height)) - y,
  };
}

/** Which choice made this crop, as far as its place tells. */
export function fitOfCrop(scene: Scene, crop: Rect): CropFit {
  for (const fit of ["clean", "all"] as const) {
    const other = cropFor(scene, fit, null, 192);
    if (!other) continue;
    const near = 0.02 * Math.max(other.width, other.height);
    if (
      Math.abs(other.x - crop.x) < near &&
      Math.abs(other.y - crop.y) < near &&
      Math.abs(other.x + other.width - crop.x - crop.width) < near &&
      Math.abs(other.y + other.height - crop.y - crop.height) < near
    ) {
      return fit;
    }
  }
  return "free";
}

export function sameCrop(a: Rect | null | undefined, b: Rect | null | undefined): boolean {
  if (!a || !b) return a === b;
  return a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height;
}

/** The choice that holds for the crop on the stage. */
export function currentFit(engine: PeEngine | null): CropFit {
  const kept = usePictureState.getState().cropFit;
  return kept && engine && sameCrop(kept.crop, engine.cropOrCanvas) ? kept.fit : "free";
}

export function useFraming(engine: PeEngine | null, commits: EditorCommits): Framing {
  const shape = usePictureState((state) => state.cropShape);
  React.useEffect(() => {
    engine?.setCropAspect(shape);
  }, [engine, shape]);

  // The crop follows while the picture turns. What it follows is decided when
  // the turn starts: the stage then has a crop that no choice made.
  React.useEffect(() => {
    if (!engine) return;
    let turning: { fit: CropFit; crop: CropRect } | null = null;
    let quick = true;
    engine.setCropForTurn(() => {
      const now = engine.cropOrCanvas;
      if (!turning || !sameCrop(turning.crop, now)) {
        turning = { fit: currentFit(engine), crop: now };
        quick = true;
      }
      if (turning.fit === "free" || !quick) return null;
      const started = performance.now();
      const crop = cropFor(engine.scene, turning.fit, usePictureState.getState().cropShape, 112);
      quick = performance.now() - started < LIVE_BUDGET_MS;
      if (!crop) return null;
      turning = { fit: turning.fit, crop };
      usePictureState.getState().setCropFit(turning);
      return crop;
    });
    return () => engine.setCropForTurn(null);
  }, [engine]);

  return React.useMemo(() => {
    // Some projections cannot be as sharp as others within the largest canvas.
    // Going on from there keeps the sharpness from before.
    let last: { width: number; height: number; density: number } | null = null;
    const remember = (fit: CropFit, crop: Rect) =>
      usePictureState.getState().setCropFit({ fit, crop });
    const cropCommand = ({ x, y, width, height }: Rect): Command => [
      "editor_set_crop_rect",
      { x, y, width, height },
    ];
    const apply = (fit: Exclude<CropFit, "free">, forShape: number | null) => {
      if (!engine) return;
      const crop = cropFor(engine.scene, fit, forShape);
      if (!crop) return;
      remember(fit, crop);
      void commits.crop(crop);
    };
    /** The commands for a canvas and a crop that suit the photos. */
    const canvasFor = (
      stage: PeEngine,
      projection: ProjectionId,
      fit: Exclude<CropFit, "free">,
    ): Command[] => {
      const { view } = stage.scene;
      const density =
        last && last.width === view.baseW && last.height === view.baseH
          ? last.density
          : pixelsPerRadian(view);
      const plan = planProjection(stage.scene, projection, density);
      last = { ...plan.size, density };
      const crop = cropFor(plan.scene, fit, usePictureState.getState().cropShape) ?? plan.crop;
      remember(fit, crop);
      const steps: Command[] = [
        ["editor_set_output_size", { width: plan.size.width, height: plan.size.height }],
      ];
      if (plan.hfovDeg !== null) {
        steps.push(["editor_set_rectilinear_hfov", { hfov_deg: plan.hfovDeg }]);
      }
      if (plan.compression !== null) {
        steps.push([
          "editor_set_projection_compression",
          { projection: projectionWireValue(projection), compression: plan.compression },
        ]);
      }
      return [...steps, cropCommand(crop)];
    };
    /** The crop that keeps the choice true for what the stage shows now. */
    const follow = (): Command[] => {
      const fit = currentFit(engine);
      const crop =
        engine && fit !== "free"
          ? cropFor(engine.scene, fit, usePictureState.getState().cropShape)
          : null;
      if (!crop) return [];
      remember(fit, crop);
      return [cropCommand(crop)];
    };
    return {
      photos: async (poses) => {
        const moves = poses.map(({ id, angles: [yaw, pitch, roll] }): Command => [
          "project_set_image_pose",
          { image_id: id, yaw_deg: yaw, pitch_deg: pitch, roll_deg: roll },
        ]);
        await commits.batch([...moves, ...follow()]);
      },
      turn: async (yaw, pitch, roll) => {
        const rotate: Command = [
          "editor_set_rotation",
          { yaw_deg: yaw, pitch_deg: pitch, roll_deg: roll },
        ];
        await commits.batch([rotate, ...follow()]);
      },
      crop: async (rect) => {
        if (rect) remember("free", rect);
        await commits.crop(rect);
      },
      setFit: (fit) => {
        usePictureState.getState().setEditingCrop(fit === "free");
        if (fit !== "free") apply(fit, usePictureState.getState().cropShape);
        else if (engine) remember("free", engine.cropOrCanvas);
      },
      setShape: (next) => {
        const fit = currentFit(engine);
        usePictureState.getState().setCropShape(next);
        if (fit !== "free") apply(fit, next);
        else if (engine && next !== null) {
          const { baseW, baseH } = engine.scene.view;
          const crop = shapeCrop(engine.cropOrCanvas, next, { width: baseW, height: baseH });
          remember("free", crop);
          void commits.crop(crop);
        }
      },
      setProjection: (projection) => {
        if (!engine || engine.scene.view.projection === projection) return;
        // A crop drawn by hand belongs to the old projection.
        const fit = currentFit(engine) === "clean" ? "clean" : "all";
        void commits.batch([
          ["editor_set_projection", { projection: projectionWireValue(projection) }],
          ...canvasFor(engine, projection, fit),
        ]);
      },
      refit: (fit, canvas, before) => {
        if (!engine) return;
        const { view } = engine.scene;
        if (canvas) {
          const projection = view.projection as ProjectionId;
          void commits.batch(canvasFor(engine, projection, fit), before);
          return;
        }
        const crop = cropFor(engine.scene, fit, usePictureState.getState().cropShape);
        if (!crop) return;
        remember(fit, crop);
        if (!sameCrop(crop, engine.cropOrCanvas)) void commits.batch([cropCommand(crop)], before);
      },
      setCompression: async (value) => {
        if (!engine) return;
        const fit = currentFit(engine);
        const crop =
          fit === "free" ? null : cropFor(engine.scene, fit, usePictureState.getState().cropShape);
        if (crop) remember(fit, crop);
        await commits.batch([
          [
            "editor_set_projection_compression",
            {
              projection: projectionWireValue(engine.scene.view.projection as ProjectionId),
              compression: value,
            },
          ],
          ...(crop ? [cropCommand(crop)] : []),
        ]);
      },
    };
  }, [engine, commits]);
}
