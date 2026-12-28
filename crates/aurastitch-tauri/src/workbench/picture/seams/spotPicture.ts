/** Pictures of a spot as single photos show it, drawn from the photos that are
 * on the graphics card already. That takes milliseconds, where reading the
 * files takes seconds. */

import type { SceneImage } from "../../renderer/core/Scene";
import type { PeEngine } from "../../renderer/PeEngine";
import { evenInsets, fitRect, type Rect } from "../stage/viewport";
import { boundsOf, type Point, pixelInPhoto, type Spot } from "./spot";

/** Longest edge of the photos on the graphics card. */
const TEXTURE_PX = 2048;

/** Draws `shown` (base pixels) of single photos into the targets. */
export function drawPhotos(
  engine: PeEngine,
  shots: Array<{ target: HTMLCanvasElement; id: number; shown: Rect }>,
): void {
  const { renderer, scene } = engine;
  if (!renderer) return;
  const base = { width: scene.view.baseW, height: scene.view.baseH };
  renderer.snapshots(
    shots.flatMap(({ target, id, shown }) => {
      const photo = scene.getImage(id);
      if (!photo) return [];
      return [
        {
          target,
          scene: Object.assign(Object.create(scene) as typeof scene, {
            displayMode: "blended" as const,
            exposureScale: 1,
            drawable: (): SceneImage[] => [photo],
          }),
          fit: fitRect(target, base, shown, evenInsets(0)),
        },
      ];
    }),
  );
}

/** Whether the photo on the graphics card is too coarse for a picture of
 * `pixels` pixels of this place, while its file has more detail. */
export function isCoarse(
  engine: PeEngine,
  id: number,
  spot: { x: number; y: number; radius: number },
  pixels: number,
): boolean {
  const photo = engine.scene.getImage(id);
  if (!photo) return false;
  const long = Math.max(photo.imgW, photo.imgH);
  if (long <= TEXTURE_PX) return false;
  const reach = spot.radius / 2;
  const a = pixelInPhoto(engine.scene, photo, spot.x - reach, spot.y);
  const b = pixelInPhoto(engine.scene, photo, spot.x + reach, spot.y);
  if (!a || !b) return false;
  const across = 2 * Math.hypot(a[0] - b[0], a[1] - b[1]);
  return (across * TEXTURE_PX) / long < pixels * 0.6;
}

/** The spot as the photo shows it, with a soft edge, to lie on the picture
 * until the finished one follows. */
export function drawPatch(
  engine: PeEngine,
  id: number,
  spot: Spot,
  dabs: Point[],
  radius: number,
): { canvas: HTMLCanvasElement; box: Rect } | null {
  const stage = engine.canvasElement;
  if (!engine.renderer || !stage || stage.clientWidth === 0) return null;
  const crop = engine.cropOrCanvas;
  const whole = boundsOf(spot, radius);
  const x = Math.max(whole.x, crop.x);
  const y = Math.max(whole.y, crop.y);
  const box = {
    x,
    y,
    width: Math.min(whole.x + whole.width, crop.x + crop.width) - x,
    height: Math.min(whole.y + whole.height, crop.y + crop.height) - y,
  };
  if (box.width <= 0 || box.height <= 0) return null;
  const perBasePixel =
    (engine.viewModel.scaleU * stage.clientWidth * (window.devicePixelRatio || 1)) /
    engine.scene.view.baseW;
  // Never larger than what the card draws in one go.
  const scale = Math.min(perBasePixel, stage.width / box.width, stage.height / box.height);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(box.width * scale));
  canvas.height = Math.max(1, Math.round(box.height * scale));
  drawPhotos(engine, [{ target: canvas, id, shown: box }]);
  const shape = document.createElement("canvas");
  shape.width = canvas.width;
  shape.height = canvas.height;
  const pen = shape.getContext("2d");
  const context = canvas.getContext("2d");
  if (!pen || !context) return null;
  pen.scale(canvas.width / box.width, canvas.height / box.height);
  pen.translate(0.5 - box.x, 0.5 - box.y);
  pen.lineCap = "round";
  pen.lineJoin = "round";
  const rings = 8;
  for (let ring = 0; ring < rings; ring += 1) {
    // Together these come close to full in the middle and fade at the rim.
    pen.globalAlpha = ring === rings - 1 ? 1 : 1 / (rings - ring);
    pen.lineWidth = 2 * radius * (1 - (0.18 * ring) / (rings - 1));
    pen.beginPath();
    pen.moveTo(dabs[0].x, dabs[0].y);
    for (const dab of dabs) pen.lineTo(dab.x, dab.y);
    if (dabs.length === 1) pen.lineTo(dabs[0].x + 0.01, dabs[0].y);
    pen.stroke();
  }
  context.globalCompositeOperation = "destination-in";
  context.drawImage(shape, 0, 0);
  return { canvas, box };
}
