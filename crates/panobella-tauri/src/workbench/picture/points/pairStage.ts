/** Two photos beside each other with their points: zoom, pointer, keys and
 * drawing, all outside React. Side 0 is the photo that comes first. */

import type { SceneImage } from "../../renderer/core/Scene";
import { followWheel, PhotoView } from "../masks/photoView";
import { KeyboardCursor } from "../stage/keyboardCursor";
import type { StageView } from "../stage/stageView";
import { sameDetail } from "./geometry";
import { freshCanvas, type MarkColors, markColors, ring, strokeOver } from "./marks";
import { findPartner, greyPart, type Partner, PATCH, SEARCH } from "./partner";
import type { MatchPoint } from "./pointList";

export type Place = [number, number];
export type SideIndex = 0 | 1;
export type Size = { width: number; height: number };

export type SideElements = {
  /** Takes the pointer and has the size of the visible area. */
  stage: HTMLElement;
  /** Holds the picture; placed and sized here. */
  photo: HTMLElement;
  picture: HTMLImageElement;
  marks: HTMLCanvasElement;
  loupe: HTMLCanvasElement;
  cursor: HTMLElement;
};

export type PairData = {
  points: MatchPoint[];
  bad: ReadonlySet<string>;
  chosen: string | null;
  hovered: string | null;
  /** Both photos move together. */
  linked: boolean;
  /** A sure partner is taken without a second click. */
  findPartners: boolean;
  loupe: { pixels: number; zoom: number };
};

export type PairCallbacks = {
  onChoose: (key: string | null) => void;
  /** The first half of a point is set or given up. */
  onHalf: (side: SideIndex | null) => void;
  onAdd: (at: [Place, Place]) => void;
  onMove: (point: MatchPoint, side: SideIndex, at: Place) => void;
  /** More detail than the picture has would be visible now. */
  onSharper: (side: SideIndex) => void;
};

type Side = SideElements & {
  view: PhotoView;
  size: Size;
  keys: KeyboardCursor;
  /** The picture is good enough to compare details. */
  sharp: boolean;
  /** The largest picture was asked for. */
  asked: boolean;
};
type Gesture = {
  side: SideIndex;
  start: Place;
  last: Place;
  moved: boolean;
  /** The point under the pointer; without one the photo moves. */
  point: MatchPoint | null;
  pan: boolean;
};

const HIT_PX = 12;
const DRAG_PX = 3;
const other = (side: SideIndex): SideIndex => (side === 0 ? 1 : 0);
const round = (value: number) => Math.round(value * 10) / 10;

export class PairStage implements StageView {
  /** The side that the zoom keys act on. */
  active: SideIndex = 0;
  private readonly sides: [Side, Side];
  private data: PairData;
  private held = false;
  /** Set while one side follows the other, or both are placed from here. */
  private quiet = false;
  private frame = 0;
  private gesture: Gesture | null = null;
  private half: { side: SideIndex; at: Place; guess: Partner | null } | null = null;
  /** Points on their way to the project, so that nothing blinks. */
  private arriving: [Place, Place] | null = null;
  private moved: { key: string; side: SideIndex; at: Place } | null = null;
  private pointer: { side: SideIndex; at: Place } | null = null;
  private readonly colors: MarkColors;
  private readonly stops: Array<() => void> = [];

  constructor(
    elements: [SideElements, SideElements],
    sizes: [Size, Size],
    private readonly cameras: () => [SceneImage, SceneImage] | null,
    data: PairData,
    private readonly callbacks: PairCallbacks,
  ) {
    this.data = data;
    this.colors = markColors(elements[0].marks);
    this.sides = [this.sideOf(0, elements[0], sizes[0]), this.sideOf(1, elements[1], sizes[1])];
    this.quietly(() => {
      for (const { view } of this.sides) view.resetView();
    });
    this.showPoints();
  }

  private sideOf(index: SideIndex, elements: SideElements, size: Size): Side {
    const { stage } = elements;
    const view = new PhotoView(() => this.changed(index));
    view.canvasElement = stage;
    view.photo = size;
    const keys = new KeyboardCursor({
      size: () => ({ width: stage.clientWidth, height: stage.clientHeight }),
      moved: (x, y) => {
        this.active = index;
        this.pointer = { side: index, at: [x, y] };
        this.redraw();
      },
      click: (x, y) => this.click(index, [x, y]),
      begin: (x, y) => this.press(index, [x, y], false),
      extend: (x, y) => this.drag([x, y]),
      end: () => this.release(keys.position),
    });
    this.stops.push(followWheel(stage, view));
    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(() => this.quietly(() => view.resized()));
      observer.observe(stage);
      this.stops.push(() => observer.disconnect());
    }
    const enter = () => {
      this.active = index;
    };
    stage.addEventListener("pointerenter", enter);
    elements.cursor.addEventListener("focus", enter);
    this.stops.push(() => {
      stage.removeEventListener("pointerenter", enter);
      elements.cursor.removeEventListener("focus", enter);
    });
    return { ...elements, view, size, keys, sharp: false, asked: false };
  }

  dispose(): void {
    cancelAnimationFrame(this.frame);
    for (const stop of this.stops) stop();
  }

  update(data: PairData): void {
    if (data.points !== this.data.points) {
      this.arriving = null;
      this.moved = null;
    }
    this.data = data;
    this.redraw();
  }
  /** A command failed: what is not in the project goes away. */
  forget(): void {
    this.arriving = null;
    this.moved = null;
    this.redraw();
  }
  pictureLoaded(side: SideIndex, sharp: boolean): void {
    this.sides[side].sharp ||= sharp;
    if (sharp) this.sides[side].stage.dataset.sharp = "";
    this.redraw();
  }

  // ---- StageView ----

  get canvasElement(): HTMLElement {
    return this.sides[this.active].stage;
  }
  get panHeld(): boolean {
    return this.held;
  }
  set panHeld(held: boolean) {
    this.held = held;
    this.showCursor();
  }
  zoomAt(x: number, y: number, factor: number): void {
    this.sides[this.active].view.zoomAt(x, y, factor);
  }
  resetView(): void {
    this.quietly(() => {
      for (const { view } of this.sides) view.resetView();
    });
  }

  // ---- View ----

  private quietly(run: () => void): void {
    const before = this.quiet;
    this.quiet = true;
    run();
    this.quiet = before;
    this.redraw();
  }

  private changed(index: SideIndex): void {
    if (this.sides && !this.quiet && this.data.linked) this.follow(index);
    this.redraw();
  }

  /** The other side shows the same detail in its middle. */
  private follow(index: SideIndex): void {
    const { stage, view } = this.sides[index];
    const at = view.pixelAt(stage.clientWidth / 2, stage.clientHeight / 2);
    const there = this.partnerPlace(index, at);
    this.quietly(() => this.sides[other(index)].view.showAt(...there, view.scale));
  }

  /** Where the other photo shows a detail; as good as is known. */
  private partnerPlace(from: SideIndex, at: Place): Place {
    const to = other(from);
    const exact = this.mapped(from, at);
    if (exact) return exact;
    const { points } = this.data;
    if (points.length > 0) {
      const middle = (values: number[]) => values.sort((a, b) => a - b)[values.length >> 1];
      const shift = (axis: 0 | 1) =>
        middle(points.map((point) => point.at[to][axis] - point.at[from][axis]));
      return [at[0] + shift(0), at[1] + shift(1)];
    }
    const [a, b] = [this.sides[from].size, this.sides[to].size];
    return [(at[0] * b.width) / a.width, (at[1] * b.height) / a.height];
  }
  private mapped(from: SideIndex, at: Place): Place | null {
    const cameras = this.cameras();
    return cameras && sameDetail(cameras[from], cameras[other(from)], at);
  }

  /** Both sides as large as possible with all points of the pair. */
  private showPoints(): void {
    const { points } = this.data;
    if (points.length === 0) return;
    const boxes = ([0, 1] as const).map((side) => boxOf(points, side, this.sides[side].size));
    const scale = Math.min(
      1,
      ...boxes.map((box, side) => {
        const { stage } = this.sides[side];
        return scaleFor(box, { width: stage.clientWidth, height: stage.clientHeight });
      }),
    );
    this.quietly(() => {
      for (const side of [0, 1] as const) {
        const box = boxes[side];
        this.sides[side].view.showAt(box.x + box.width / 2, box.y + box.height / 2, scale);
      }
    });
  }

  /** Brings a point to the middle of both sides. */
  showPoint(key: string): void {
    const point = this.data.points.find((entry) => entry.key === key);
    if (!point) return;
    const scale = Math.max(this.sides[0].view.scale, 0.5);
    this.quietly(() => {
      for (const side of [0, 1] as const) this.sides[side].view.showAt(...point.at[side], scale);
    });
    for (const side of [0, 1] as const)
      this.sides[side].keys.put(...this.toStage(side, point.at[side]));
  }

  private toStage(side: SideIndex, at: Place): Place {
    const { view } = this.sides[side];
    return [view.x + (at[0] + 0.5) * view.scale, view.y + (at[1] + 0.5) * view.scale];
  }
  private toPhoto(side: SideIndex, at: Place): Place {
    const { view, size } = this.sides[side];
    const [x, y] = view.pixelAt(...at);
    return [
      round(Math.min(size.width - 1, Math.max(0, x - 0.5))),
      round(Math.min(size.height - 1, Math.max(0, y - 0.5))),
    ];
  }
  private onPhoto(side: SideIndex, at: Place): boolean {
    const { view, size } = this.sides[side];
    const [x, y] = view.pixelAt(...at);
    return x >= 0 && y >= 0 && x <= size.width && y <= size.height;
  }

  // ---- Pointer and keys ----

  private pointAt(side: SideIndex, at: Place): MatchPoint | null {
    let best: MatchPoint | null = null;
    let least = HIT_PX;
    for (const point of this.data.points) {
      const [x, y] = this.toStage(side, point.at[side]);
      // The chosen one can be taken again, also among others.
      const far = Math.hypot(x - at[0], y - at[1]) - (point.key === this.data.chosen ? 4 : 0);
      if (far >= least) continue;
      least = far;
      best = point;
    }
    return best;
  }

  press(side: SideIndex, at: Place, pan: boolean): void {
    this.active = side;
    this.sides[side].keys.put(...at);
    const moves = pan || this.held;
    const point = moves ? null : this.pointAt(side, at);
    this.gesture = { side, start: at, last: at, moved: false, point, pan: moves };
    if (point) this.callbacks.onChoose(point.key);
    this.pointer = { side, at };
    this.showCursor();
    this.redraw();
  }

  /** The pointer moves, with or without a button held. */
  move(side: SideIndex, at: Place): void {
    if (this.gesture) {
      this.sides[this.gesture.side].keys.put(...at);
      this.drag(at);
      return;
    }
    this.pointer = { side, at };
    this.showCursor();
    this.redraw();
  }
  leave(): void {
    if (this.gesture) return;
    this.pointer = null;
    this.redraw();
  }

  private drag(at: Place): void {
    const { gesture } = this;
    if (!gesture) return;
    if (!gesture.moved) {
      const far = Math.hypot(at[0] - gesture.start[0], at[1] - gesture.start[1]);
      if (far < DRAG_PX) return;
      gesture.moved = true;
    }
    const { side, point } = gesture;
    if (point) {
      // The point keeps its distance to the pointer.
      const [x, y] = this.toStage(side, point.at[side]);
      const to: Place = [x + at[0] - gesture.start[0], y + at[1] - gesture.start[1]];
      this.moved = { key: point.key, side, at: this.toPhoto(side, to) };
      this.pointer = { side, at: to };
      this.redraw();
    } else {
      this.sides[side].view.panBy(gesture.last[0] - at[0], gesture.last[1] - at[1]);
      this.pointer = null;
    }
    gesture.last = at;
    this.showCursor();
  }

  release(at: Place): void {
    const { gesture, moved } = this;
    this.gesture = null;
    this.showCursor();
    if (!gesture) return;
    if (gesture.moved) {
      if (gesture.point && moved) this.callbacks.onMove(gesture.point, moved.side, moved.at);
      return;
    }
    if (!gesture.point && !gesture.pan) this.click(gesture.side, at);
  }
  /** The system took the gesture away. */
  cancel(): void {
    this.gesture = null;
    this.moved = null;
    this.showCursor();
    this.redraw();
  }

  /** Arrow keys and Enter on the cursor of a side. */
  keyDown(side: SideIndex, event: KeyboardEvent): boolean {
    return this.sides[side].keys.keyDown(event);
  }
  keyUp(side: SideIndex, key: string): boolean {
    return this.sides[side].keys.keyUp(key);
  }
  blur(side: SideIndex): void {
    this.sides[side].keys.stop();
    this.redraw();
  }

  private click(side: SideIndex, at: Place): void {
    this.active = side;
    const point = this.pointAt(side, at);
    if (point) {
      this.callbacks.onChoose(point.key);
      return;
    }
    if (!this.onPhoto(side, at)) return;
    const place = this.toPhoto(side, at);
    if (this.half && this.half.side !== side) {
      this.finish(this.half.side, this.half.at, place);
      return;
    }
    const guess = this.partner(side, place);
    if (guess?.sure && this.data.findPartners) {
      this.finish(side, place, guess.at);
      return;
    }
    this.half = { side, at: place, guess };
    this.callbacks.onChoose(null);
    this.callbacks.onHalf(side);
    const to = other(side);
    const target = guess?.at ?? this.partnerPlace(side, place);
    const beside = this.sides[to];
    this.quietly(() => beside.view.showAt(...target, this.sides[side].view.scale));
    beside.keys.put(...this.toStage(to, target));
    this.pointer = null;
    beside.cursor.focus({ preventScroll: true });
    this.redraw();
  }

  /** Gives up a point that has only one half. */
  dropHalf(): void {
    if (!this.half) return;
    this.half = null;
    this.redraw();
  }

  private finish(side: SideIndex, at: Place, there: Place): void {
    const pair: [Place, Place] = side === 0 ? [at, there] : [there, at];
    const ends = pair.map(([x, y]): Place => [round(x), round(y)]) as [Place, Place];
    this.half = null;
    this.arriving = ends;
    this.callbacks.onHalf(null);
    this.callbacks.onAdd(ends);
    this.redraw();
  }

  /** The same detail in the other photo. */
  private partner(from: SideIndex, at: Place): Partner | null {
    const to = other(from);
    const there = this.mapped(from, at);
    if (!there) return null;
    const guess = { at: there, sure: false };
    const [a, b] = [this.sides[from], this.sides[to]];
    if (!a.sharp || !b.sharp || !a.picture.naturalWidth || !b.picture.naturalWidth) return guess;
    const near = greyPart(a.picture, a.size, at, 2 * PATCH);
    const far = greyPart(b.picture, b.size, there, SEARCH + 2 * PATCH);
    return near && far ? findPartner(near, far, at, (place) => this.mapped(from, place)) : guess;
  }

  // ---- Drawing ----

  private showCursor(): void {
    const { gesture, pointer } = this;
    for (const side of [0, 1] as const) {
      const { stage } = this.sides[side];
      const mine = gesture?.side === side ? gesture : null;
      stage.dataset.cursor = mine
        ? mine.moved && !mine.point
          ? "panning"
          : mine.point
            ? "point"
            : ""
        : this.held
          ? "pan"
          : pointer?.side === side && this.pointAt(side, pointer.at)
            ? "point"
            : "";
    }
  }

  private redraw(): void {
    if (this.frame || !this.sides) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      for (const side of [0, 1] as const) this.draw(side);
    });
  }

  private draw(index: SideIndex): void {
    const side = this.sides[index];
    const { view, size, stage, photo, marks, picture } = side;
    const { data, colors } = this;
    photo.style.setProperty("--x", `${view.x}px`);
    photo.style.setProperty("--y", `${view.y}px`);
    photo.style.setProperty("--w", `${size.width * view.scale}px`);
    photo.style.setProperty("--h", `${size.height * view.scale}px`);
    if (side.sharp && !side.asked && view.scale * size.width > 1.15 * picture.naturalWidth) {
      side.asked = true;
      this.callbacks.onSharper(index);
    }
    const spot = side.keys.position;
    side.cursor.style.setProperty("--x", `${spot[0]}px`);
    side.cursor.style.setProperty("--y", `${spot[1]}px`);

    const [width, height] = [stage.clientWidth, stage.clientHeight];
    const context = freshCanvas(marks, width, height);
    if (context) {
      const place = (point: MatchPoint, which: SideIndex): Place =>
        this.moved?.key === point.key && this.moved.side === which
          ? this.moved.at
          : point.at[which];
      const good = new Path2D();
      const bad = new Path2D();
      const misses = new Path2D();
      const strong: Array<{ point: MatchPoint; at: Place }> = [];
      for (const point of data.points) {
        const at = this.toStage(index, place(point, index));
        const chosen = point.key === data.chosen || point.key === data.hovered;
        const off = data.bad.has(point.key);
        if (chosen || off) {
          // A line to where the other photo says that the point belongs.
          const there = this.mapped(other(index), place(point, other(index)));
          if (there) {
            misses.moveTo(...at);
            misses.lineTo(...this.toStage(index, there));
          }
        }
        if (at[0] < -20 || at[1] < -20 || at[0] > width + 20 || at[1] > height + 20) continue;
        if (chosen) strong.push({ point, at });
        else ring(off ? bad : good, at[0], at[1], off ? 8 : 6.5);
      }
      strokeOver(context, misses, 1.4, colors.bad, colors.edge);
      strokeOver(context, good, 1.8, colors.good, colors.edge);
      strokeOver(context, bad, 3, colors.bad, colors.edge);
      for (const { point, at } of strong) {
        this.target(context, at, data.bad.has(point.key) ? colors.bad : colors.good);
        label(context, at, String(point.number), width);
      }
      if (this.arriving)
        this.target(context, this.toStage(index, this.arriving[index]), colors.good);
      const { half } = this;
      if (half) {
        const at = half.side === index ? half.at : half.guess?.at;
        if (at) {
          if (half.side !== index) context.setLineDash([5, 5]);
          this.target(context, this.toStage(index, at), colors.good);
          context.setLineDash([]);
        }
      }
    }
    this.drawLoupe(index);
  }

  /** A ring with four short lines that leave the middle free. */
  private target(context: CanvasRenderingContext2D, [x, y]: Place, color: string): void {
    const path = new Path2D();
    ring(path, x, y, 11);
    for (const [dx, dy] of [
      [1, 0],
      [-1, 0],
      [0, 1],
      [0, -1],
    ]) {
      path.moveTo(x + dx * 4, y + dy * 4);
      path.lineTo(x + dx * 17, y + dy * 17);
    }
    strokeOver(context, path, 2, color, this.colors.edge);
  }

  private drawLoupe(index: SideIndex): void {
    const { loupe, picture, size, stage, sharp, view } = this.sides[index];
    const { pixels, zoom } = this.data.loupe;
    const { pointer, gesture } = this;
    // Pixels of the loaded picture, as many as the preference says.
    const perPixel = size.width / Math.max(1, picture.naturalWidth);
    const shown =
      sharp &&
      pointer?.side === index &&
      !this.held &&
      !(gesture?.moved && !gesture.point) &&
      // Without this the loupe would show less than the photo itself.
      zoom > 1.4 * view.scale * perPixel;
    loupe.hidden = !shown;
    if (!shown || !pointer) return;
    const across = Math.max(80, Math.min(260, pixels * zoom));
    const context = freshCanvas(loupe, across, across);
    if (!context) return;
    const [x, y] = view.pixelAt(...pointer.at);
    const part = across / zoom;
    context.imageSmoothingQuality = "high";
    context.drawImage(
      picture,
      x / perPixel - part / 2,
      y / perPixel - part / 2,
      part,
      part,
      0,
      0,
      across,
      across,
    );
    const cross = new Path2D();
    const middle = across / 2;
    for (const [dx, dy] of [
      [1, 0],
      [-1, 0],
      [0, 1],
      [0, -1],
    ]) {
      cross.moveTo(middle + dx * 5, middle + dy * 5);
      cross.lineTo(middle + dx * 16, middle + dy * 16);
    }
    strokeOver(context, cross, 1.4, this.colors.good, this.colors.edge);
    const gap = 22;
    const left = pointer.at[0] + gap + across > stage.clientWidth;
    const above = pointer.at[1] + gap + across > stage.clientHeight;
    loupe.style.setProperty("--x", `${pointer.at[0] + (left ? -gap - across : gap)}px`);
    loupe.style.setProperty("--y", `${pointer.at[1] + (above ? -gap - across : gap)}px`);
    loupe.style.setProperty("--size", `${across}px`);
  }
}

function label(
  context: CanvasRenderingContext2D,
  [x, y]: Place,
  text: string,
  stageWidth: number,
): void {
  context.font = '600 12px "Inter Variable", Inter, sans-serif';
  const width = context.measureText(text).width + 12;
  const left = x + 20 + width > stageWidth ? x - 20 - width : x + 20;
  const pill = new Path2D();
  pill.roundRect(left, y - 10, width, 20, 6);
  context.fillStyle = "rgb(0 0 0 / 0.73)";
  context.fill(pill);
  context.fillStyle = "#ffffff";
  context.textAlign = "center";
  context.textBaseline = "middle";
  context.fillText(text, left + width / 2, y + 0.5);
}

type Box = { x: number; y: number; width: number; height: number };

/** The part of a photo with all points of the pair, never a tiny one. */
export function boxOf(points: MatchPoint[], side: SideIndex, size: Size): Box {
  if (points.length === 0) return { x: 0, y: 0, ...size };
  const xs = points.map((point) => point.at[side][0]);
  const ys = points.map((point) => point.at[side][1]);
  const [x0, x1] = [Math.min(...xs), Math.max(...xs)];
  const [y0, y1] = [Math.min(...ys), Math.max(...ys)];
  const width = Math.max(x1 - x0, size.width / 8);
  const height = Math.max(y1 - y0, size.height / 8);
  return { x: (x0 + x1 - width) / 2, y: (y0 + y1 - height) / 2, width, height };
}

const MARGIN = 44;
export function scaleFor(box: Box, stage: Size): number {
  return Math.min(
    Math.max(40, stage.width - 2 * MARGIN) / box.width,
    Math.max(40, stage.height - 2 * MARGIN) / box.height,
  );
}

/** Beside each other or one above the other: whichever shows more. */
export function stackedIsLarger(boxes: [Box, Box], stage: Size): boolean {
  const least = (part: Size) => Math.min(...boxes.map((box) => scaleFor(box, part)));
  return (
    least({ width: stage.width, height: stage.height / 2 }) >
    1.05 * least({ width: stage.width / 2, height: stage.height })
  );
}
