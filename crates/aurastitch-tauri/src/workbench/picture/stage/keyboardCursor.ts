/** A point on the stage that the arrow keys move, for the modes that work on a
 * spot. Enter does what a click does; while Space is held it draws. */

export type CursorKey = {
  key: string;
  shiftKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  repeat: boolean;
};

export type CursorTarget = {
  /** The visible area in CSS pixels. */
  size: () => { width: number; height: number };
  moved: (x: number, y: number) => void;
  click: (x: number, y: number) => void;
  /** A line begins, goes on and ends. */
  begin: (x: number, y: number) => void;
  extend: (x: number, y: number) => void;
  end: () => void;
};

const STEP = 0.01;
const FINE_STEP = 0.001;

export class KeyboardCursor {
  private at: [number, number] | null = null;
  private drawing = false;

  constructor(private target: CursorTarget) {}

  /** Where it is: at first the middle, later the place of the last work. */
  get position(): [number, number] {
    const { width, height } = this.target.size();
    if (!this.at) return [width / 2, height / 2];
    return [Math.min(width, this.at[0]), Math.min(height, this.at[1])];
  }

  /** The pointer worked here, so the keys go on from here. */
  put(x: number, y: number): void {
    this.at = [x, y];
  }

  /** True when the key belongs to the cursor. */
  keyDown(event: CursorKey): boolean {
    if (event.metaKey || event.ctrlKey || event.altKey) return false;
    if (event.key === "Enter") {
      if (!event.repeat && !this.drawing) this.target.click(...this.position);
      return true;
    }
    if (event.key === " ") {
      if (!event.repeat && !this.drawing) {
        this.drawing = true;
        this.target.begin(...this.position);
      }
      return true;
    }
    const dx = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    const dy = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (dx === 0 && dy === 0) return false;
    const { width, height } = this.target.size();
    // The same length on both axes.
    const step = Math.max(width, height) * (event.shiftKey ? FINE_STEP : STEP);
    const [x, y] = this.position;
    this.at = [
      Math.min(width, Math.max(0, x + dx * step)),
      Math.min(height, Math.max(0, y + dy * step)),
    ];
    this.target.moved(...this.at);
    if (this.drawing) this.target.extend(...this.at);
    return true;
  }

  /** True when the key belongs to the cursor. */
  keyUp(key: string): boolean {
    if (key !== " ") return false;
    this.stop();
    return true;
  }

  /** Ends a line that is still being drawn, for example when focus is lost. */
  stop(): void {
    if (!this.drawing) return;
    this.drawing = false;
    this.target.end();
  }
}
