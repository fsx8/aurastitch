/** Small pictures of the panorama in other projections. */

import type { ProjectionId } from "../../renderer/math/projections";
import type { PeEngine } from "../../renderer/PeEngine";
import { cleanCrop } from "./cleanCrop";
import { shapeCrop } from "./cropDrag";
import { planProjection } from "./scenery";
import { evenInsets, fitRect } from "./viewport";

export type Miniature = {
  target: HTMLCanvasElement;
  /** Null: the panorama as it is now. */
  projection: ProjectionId | null;
};

/** Fills the targets, each with the middle of the picture in its shape. */
export function drawMiniatures(engine: PeEngine, miniatures: Miniature[]): void {
  const renderer = engine.renderer;
  if (!renderer || engine.scene.drawable().length === 0) return;
  const now = engine.scene.view.projection;
  renderer.snapshots(
    miniatures.map(({ target, projection }) => {
      const plan =
        projection && projection !== now ? planProjection(engine.scene, projection) : null;
      const scene = plan?.scene ?? engine.scene;
      const base = { width: scene.view.baseW, height: scene.view.baseH };
      const crop = plan ? (cleanCrop(scene, null, 64) ?? plan.crop) : engine.cropOrCanvas;
      return {
        target,
        scene: Object.assign(Object.create(scene) as typeof scene, {
          displayMode: "blended" as const,
          exposureScale: 1,
        }),
        fit: fitRect(
          target,
          base,
          shapeCrop(crop, target.width / Math.max(1, target.height), base),
          evenInsets(0),
        ),
      };
    }),
  );
}
