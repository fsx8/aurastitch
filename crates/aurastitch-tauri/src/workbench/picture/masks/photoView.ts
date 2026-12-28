/** Zoom and place of a flat photo on the stage. */

import type { StageView } from "../stage/stageView";

const EDGE = 34;
const MAX_SCALE = 8;

export class PhotoView implements StageView {
  panHeld = false;
  canvasElement: HTMLElement | null = null;
  /** Size of the photo. */
  photo = { width: 1, height: 1 };
  /** Stage pixels for one pixel of the photo, and where its corner lies. */
  scale = 1;
  x = 0;
  y = 0;
  /** Nobody has zoomed or moved it. */
  private fitted = true;

  constructor(private readonly changed: () => void) {}

  private get stage(): { width: number; height: number } {
    return {
      width: this.canvasElement?.clientWidth ?? 0,
      height: this.canvasElement?.clientHeight ?? 0,
    };
  }
  private get fit(): number {
    const { width, height } = this.stage;
    return Math.max(
      1e-4,
      Math.min((width - 2 * EDGE) / this.photo.width, (height - 2 * EDGE) / this.photo.height),
    );
  }

  resetView(): void {
    this.fitted = true;
    this.scale = this.fit;
    this.place();
  }

  /** The stage has another size. */
  resized(): void {
    if (this.fitted || this.scale < this.fit) this.resetView();
    else this.place();
  }

  zoomAt(x: number, y: number, factor: number): void {
    const { fit } = this;
    const next = Math.min(Math.max(MAX_SCALE, fit), Math.max(fit, this.scale * factor));
    this.fitted = next === fit;
    this.x = x - ((x - this.x) * next) / this.scale;
    this.y = y - ((y - this.y) * next) / this.scale;
    this.scale = next;
    this.place();
  }

  panBy(dx: number, dy: number): void {
    this.x -= dx;
    this.y -= dy;
    this.place();
  }

  /** The pixel of the photo at a place on the stage. */
  pixelAt(x: number, y: number): [number, number] {
    return [(x - this.x) / this.scale, (y - this.y) / this.scale];
  }

  /** Keeps the photo in the middle, or its edges near those of the stage. */
  private place(): void {
    const { width, height } = this.stage;
    const along = (at: number, length: number, room: number) =>
      length + 2 * EDGE <= room
        ? (room - length) / 2
        : Math.min(EDGE, Math.max(room - EDGE - length, at));
    this.x = along(this.x, this.photo.width * this.scale, width);
    this.y = along(this.y, this.photo.height * this.scale, height);
    this.changed();
  }
}
