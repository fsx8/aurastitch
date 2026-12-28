/** The mask of one photo as it is on screen: one canvas for what is hidden and
 * one for what is kept. Strokes are painted with the arithmetic of the backend
 * (`MaskImage::draw_brush`), so nothing jumps when the stored mask follows. */

import { softBrushAlpha } from "../../panoramaEditor/masking/maskStrokeTool";
import type { MaskChannel } from "./maskState";

export type Dab = { x: number; y: number };

/** Longest edge of the canvases. */
export const RASTER_PX = 2048;

export type Brush = {
  /** In pixels of the photo. */
  radius: number;
  value: number;
  hardness: number;
};

export class MaskRaster {
  /** Whether a channel may hold something. */
  readonly used: [boolean, boolean] = [false, false];
  private stamps: [take: HTMLCanvasElement, add: HTMLCanvasElement | null] | null = null;
  private stampKey = "";

  constructor(
    readonly canvases: [HTMLCanvasElement, HTMLCanvasElement],
    /** Size of the photo. */
    private readonly photo: { width: number; height: number },
    private readonly colors: [string, string],
  ) {
    const scale = Math.min(1, RASTER_PX / Math.max(photo.width, photo.height));
    for (const canvas of canvases) {
      canvas.width = Math.max(1, Math.round(photo.width * scale));
      canvas.height = Math.max(1, Math.round(photo.height * scale));
    }
  }

  private get scale(): number {
    return this.canvases[0].width / this.photo.width;
  }

  clear(): void {
    this.canvases.forEach((canvas, channel) => {
      canvas.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
      this.used[channel] = false;
    });
  }

  dab(channel: MaskChannel, brush: Brush, { x, y }: Dab): void {
    const context = this.canvases[channel].getContext("2d");
    if (!context) return;
    const { scale } = this;
    const [take, add] = this.stampsFor(brush, this.colors[channel]);
    const reach = (brush.radius + 0.5) * scale;
    const left = (x + 0.5) * scale - reach;
    const top = (y + 0.5) * scale - reach;
    // mask = mask * (1 - alpha) + value * alpha
    context.globalCompositeOperation = "destination-out";
    context.drawImage(take, left, top, 2 * reach, 2 * reach);
    if (add) {
      context.globalCompositeOperation = "lighter";
      context.drawImage(add, left, top, 2 * reach, 2 * reach);
      this.used[channel] = true;
    }
    context.globalCompositeOperation = "source-over";
  }

  /** Shows a mask as the backend draws it: red hides, green keeps. */
  show(picture: CanvasImageSource): void {
    const [{ width, height }] = this.canvases;
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return;
    context.drawImage(picture, 0, 0, width, height);
    const read = context.getImageData(0, 0, width, height);
    for (const channel of [0, 1] as const) {
      const target = this.canvases[channel].getContext("2d");
      if (!target) continue;
      const [r, g, b] = rgbOf(this.colors[channel]);
      const image = target.createImageData(width, height);
      let used = false;
      for (let at = 0; at < read.data.length; at += 4) {
        const value = read.data[at + 3] === 0 ? 0 : read.data[at + channel];
        if (value === 0) continue;
        used = true;
        image.data[at] = r;
        image.data[at + 1] = g;
        image.data[at + 2] = b;
        image.data[at + 3] = value;
      }
      target.putImageData(image, 0, 0);
      this.used[channel] = used;
    }
  }

  private stampsFor(brush: Brush, color: string) {
    const key = `${brush.radius} ${brush.value} ${brush.hardness} ${color}`;
    if (this.stamps && this.stampKey === key) return this.stamps;
    const reach = (brush.radius + 0.5) * this.scale;
    const size = Math.max(2, Math.ceil(2 * reach));
    this.stampKey = key;
    this.stamps = [
      stamp(size, brush.hardness, 1, color),
      brush.value > 0 ? stamp(size, brush.hardness, brush.value / 255, color) : null,
    ];
    return this.stamps;
  }
}

function stamp(size: number, hardness: number, strength: number, color: string) {
  const canvas = document.createElement("canvas");
  canvas.width = size;
  canvas.height = size;
  const context = canvas.getContext("2d");
  if (!context) return canvas;
  const middle = size / 2;
  const [r, g, b] = rgbOf(color);
  const at = (t: number) =>
    `rgba(${r}, ${g}, ${b}, ${Math.max(0, softBrushAlpha(t, hardness)) * strength})`;
  const gradient = context.createRadialGradient(middle, middle, 0, middle, middle, middle);
  gradient.addColorStop(0, at(0));
  gradient.addColorStop(Math.min(1, hardness), at(hardness));
  gradient.addColorStop(1, at(1));
  context.fillStyle = gradient;
  context.beginPath();
  context.arc(middle, middle, middle, 0, 2 * Math.PI);
  context.fill();
  return canvas;
}

function rgbOf(color: string): [number, number, number] {
  const hex = /^#([0-9a-f]{6})$/i.exec(color.trim())?.[1];
  const value = hex ? Number.parseInt(hex, 16) : 0xff0000;
  return [value >> 16, (value >> 8) & 255, value & 255];
}
