/** What the Points mode puts over the panorama: the photos as numbers, lines
 * between those that share points, and rings where points are too far off.
 * All of it is drawn on one canvas outside React, because it moves with the
 * picture; a single button on top of it is what the keyboard reaches. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { imageCenterWorld, worldToStage } from "../../renderer/core/Renderer";
import type { Vec3 } from "../../renderer/math/projections";
import type { PeEngine } from "../../renderer/PeEngine";
import type { StageIdle } from "../stage/StageIdle";
import { useLastInput } from "../stage/useLastInput";
import { crowded } from "./crowding";
import { photoToWorld } from "./geometry";
import { freshCanvas, type MarkColors, markColors, ring, strokeOver } from "./marks";
import type { MatchPoint, PhotoPair, PointList } from "./pointList";
import { usePointsState } from "./pointsState";
import { pixels } from "./words";
import "./points.css";

type Place = [number, number];
type Line = { pair: PhotoPair; path: Place[]; middle: Place | null };
type Drawn = {
  lines: Line[];
  /** The photos with room for their number, the one to lie on top last. */
  photos: Array<{ id: number; at: Place }>;
  /** The photos without room for it. */
  dots: Array<{ id: number; at: Place }>;
  bad: Array<{ point: MatchPoint; at: Place }>;
  labels: Array<{ pair: PhotoPair; text: string; at: Place; width: number }>;
};
type Hit = { pair: PhotoPair; point: MatchPoint | null } | { photo: number };

const PHOTO_RADIUS = 13;
const DOT_RADIUS = 3.5;
const LABEL_HEIGHT = 24;
/** So many of the worst pairs carry their number, where there is room; the
 * others show it when the pointer is on them or one of their photos is
 * selected. */
const LABELS = 4;
const CLICK_PX = 4;
const NOTHING: Drawn = { lines: [], photos: [], dots: [], bad: [], labels: [] };

export function PointsLayer(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine;
  idle: StageIdle;
  list: PointList;
  selected: ReadonlySet<number>;
  onSelect: (photo: number, add: boolean) => void;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { engine, idle, list, selected } = props;
  const { images } = props.projectState.project;
  const numbers = React.useMemo(
    () => new Map(images.map((image, index) => [image.id, index + 1])),
    [images],
  );
  // The keyboard goes on from the pair that was open last.
  const [at, setAt] = React.useState(() => {
    const { last } = usePointsState.getState();
    return Math.max(
      0,
      list.pairs.findIndex((pair) => pair.key === last),
    );
  });
  const current = list.pairs[Math.min(at, list.pairs.length - 1)] ?? null;

  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const canvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const linkRef = React.useRef<HTMLButtonElement | null>(null);
  const colors = React.useRef<MarkColors | null>(null);
  const drawn = React.useRef<Drawn>(NOTHING);
  const hover = React.useRef<Hit | null>(null);
  const latest = React.useRef({ list, selected, numbers, locale, current });
  React.useLayoutEffect(() => {
    latest.current = { list, selected, numbers, locale, current };
  });

  const draw = React.useCallback(() => {
    const canvas = canvasRef.current;
    const stage = engine.canvasElement;
    if (!canvas || !stage) return;
    const [width, height] = [stage.clientWidth, stage.clientHeight];
    const context = freshCanvas(canvas, width, height);
    const { list: all, selected: chosen, numbers: names, current: focused } = latest.current;
    const { scene, viewModel } = engine;
    const place = (world: Vec3 | null): Place | null => {
      const uv = world && worldToStage(scene, viewModel, world);
      return uv ? [uv[0] * width, uv[1] * height] : null;
    };
    const centers = new Map<number, Vec3>();
    const next: Drawn = { lines: [], photos: [], dots: [], bad: [], labels: [] };
    for (const photo of scene.drawable()) {
      const world = imageCenterWorld(photo);
      centers.set(photo.id, world);
      const spot = place(world);
      if (spot) next.photos.push({ id: photo.id, at: spot });
    }
    // The shortest way between two photos, bent as the projection bends it.
    const steps = all.pairs.length > 150 ? 4 : 10;
    const jump = (width * viewModel.scaleU) / 2;
    for (const pair of all.pairs) {
      const [a, b] = pair.photos.map((id) => centers.get(id));
      if (!a || !b) continue;
      const path: Place[] = [];
      for (let i = 0; i <= steps; i += 1) {
        const spot = place(between(a, b, i / steps));
        const last = path[path.length - 1];
        // Behind the viewer the way ends; the rest is on the other side.
        if (!spot || (last && Math.abs(spot[0] - last[0]) > jump)) break;
        path.push(spot);
      }
      if (path.length > 1) next.lines.push({ pair, path, middle: null });
    }
    for (const point of all.bad) {
      const [a, b] = point.photos.map((id) => scene.getImage(id));
      const [wa, wb] = [a && photoToWorld(a, point.at[0]), b && photoToWorld(b, point.at[1])];
      const spot = wa && wb ? place(between(wa, wb, 0.5)) : null;
      if (spot) next.bad.push({ point, at: spot });
    }

    const { hoverPair } = usePointsState.getState();
    const pointed = hover.current && "pair" in hover.current ? hover.current.pair.key : hoverPair;
    const keyed =
      document.activeElement === linkRef.current && !rootRef.current?.dataset.by
        ? focused?.key
        : null;
    const strong = pointed ?? keyed ?? null;
    colors.current ??= markColors(canvas);
    const pointedPhoto = hover.current && "photo" in hover.current ? hover.current.photo : null;
    spreadBadges(next, all.pairs, chosen, strong, pointedPhoto);
    placeLabels(next, chosen, strong, focused?.key ?? null, latest.current.locale, context);
    drawn.current = next;
    if (context) paint(context, next, colors.current, { strong, chosen, names });

    const link = linkRef.current;
    const label = next.labels.find(({ pair }) => pair.key === focused?.key);
    const line = next.lines.find(({ pair }) => pair.key === focused?.key);
    const spot = label?.at ?? line?.middle;
    if (link && spot) {
      link.style.setProperty("--x", `${spot[0]}px`);
      link.style.setProperty("--y", `${spot[1]}px`);
      link.style.setProperty("--w", `${label?.width ?? 44}px`);
    }
  }, [engine]);

  React.useEffect(() => idle.follow(draw), [draw, idle]);
  React.useLayoutEffect(draw);
  React.useEffect(
    () =>
      usePointsState.subscribe((state, before) => {
        if (state.hoverPair !== before.hoverPair) draw();
      }),
    [draw],
  );
  useLastInput(rootRef);

  const local = (event: { clientX: number; clientY: number }): Place => {
    const box = rootRef.current!.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };
  const point = (hit: Hit | null) => {
    const root = rootRef.current;
    if (!root || sameHit(hit, hover.current)) return;
    hover.current = hit;
    root.toggleAttribute("data-hit", hit !== null);
    draw();
  };
  const open = (hit: Hit, add: boolean) => {
    if ("photo" in hit) {
      props.onSelect(hit.photo, add);
      return;
    }
    setAt(Math.max(0, list.pairs.indexOf(hit.pair)));
    usePointsState.getState().openPair(...hit.pair.photos, hit.point?.key ?? null);
  };

  const distance = (pair: PhotoPair) =>
    pair.error === null
      ? ""
      : `, ${tr("{error} px off on average", { error: pixels(pair.error, locale) })}`;
  return (
    <div
      ref={rootRef}
      className="pw-pointlayer"
      data-testid="points-layer"
      role="presentation"
      onPointerMove={(event) => {
        if (event.buttons === 0) point(engine.panHeld ? null : hitAt(drawn.current, local(event)));
      }}
      onPointerLeave={() => point(null)}
      onPointerDown={(event) => {
        // A drag moves the picture, also when it begins on a line.
        const start = local(event);
        const hit = event.button === 0 && !engine.panHeld ? hitAt(drawn.current, start) : null;
        if (!hit) return;
        const add = event.shiftKey || event.metaKey || event.ctrlKey;
        const up = (end: PointerEvent) => {
          window.removeEventListener("pointerup", up, true);
          window.removeEventListener("pointercancel", up, true);
          const [x, y] = local(end);
          if (end.type === "pointerup" && Math.hypot(x - start[0], y - start[1]) < CLICK_PX) {
            open(hit, add);
          }
        };
        window.addEventListener("pointerup", up, true);
        window.addEventListener("pointercancel", up, true);
      }}
    >
      <canvas ref={canvasRef} aria-hidden="true" />
      {current ? (
        <button
          ref={linkRef}
          type="button"
          className="pw-linkstop"
          aria-label={
            tr("Photos {a} and {b}, {count} points", {
              a: numbers.get(current.photos[0]) ?? "?",
              b: numbers.get(current.photos[1]) ?? "?",
              count: current.points.length,
            }) + distance(current)
          }
          title={tr("Arrow keys: next pair. Enter: look at its points.")}
          onFocus={draw}
          onBlur={draw}
          onKeyDown={(event) => {
            const step = /^Arrow(Right|Down)$/.test(event.key)
              ? 1
              : /^Arrow(Left|Up)$/.test(event.key)
                ? -1
                : 0;
            if (step === 0 || event.metaKey || event.ctrlKey || event.altKey) return;
            event.preventDefault();
            event.stopPropagation();
            setAt((at + step + list.pairs.length) % list.pairs.length);
          }}
          onClick={() => usePointsState.getState().openPair(...current.photos)}
        />
      ) : null}
    </div>
  );
}

function sameHit(a: Hit | null, b: Hit | null): boolean {
  if (!a || !b) return a === b;
  if ("photo" in a) return "photo" in b && a.photo === b.photo;
  return "pair" in b && a.pair === b.pair && a.point === b.point;
}

/** A direction on the shortest way from `a` to `b`. */
function between(a: Vec3, b: Vec3, t: number): Vec3 {
  const cos = Math.min(1, Math.max(-1, a[0] * b[0] + a[1] * b[1] + a[2] * b[2]));
  const angle = Math.acos(cos);
  const sin = Math.sin(angle);
  if (sin < 1e-6) return a;
  const [p, q] = [Math.sin((1 - t) * angle) / sin, Math.sin(t * angle) / sin];
  return [p * a[0] + q * b[0], p * a[1] + q * b[1], p * a[2] + q * b[2]];
}

/** The place at a share of the length of a line. */
function along(path: Place[], share: number): Place {
  const lengths = path.slice(1).map((to, i) => Math.hypot(to[0] - path[i][0], to[1] - path[i][1]));
  let rest = lengths.reduce((sum, length) => sum + length, 0) * share;
  for (const [i, length] of lengths.entries()) {
    if (rest <= length && length > 0) {
      const t = rest / length;
      return [
        path[i][0] + (path[i + 1][0] - path[i][0]) * t,
        path[i][1] + (path[i + 1][1] - path[i][1]) * t,
      ];
    }
    rest -= length;
  }
  return path[path.length - 1];
}

/** Where photos crowd, only some keep their number: the one under the pointer,
 * then the selected ones, those of the strong pair and those with the worst
 * pairs. */
function spreadBadges(
  next: Drawn,
  pairs: readonly PhotoPair[],
  chosen: ReadonlySet<number>,
  strong: string | null,
  pointed: number | null,
): void {
  const worst = new Map<number, number>();
  const marked = new Set<number>();
  for (const pair of pairs) {
    for (const id of pair.photos) {
      worst.set(id, Math.max(worst.get(id) ?? 0, pair.error ?? 0));
      if (pair.key === strong) marked.add(id);
    }
  }
  const rank = (id: number) => (id === pointed ? 3 : chosen.has(id) ? 2 : marked.has(id) ? 1 : 0);
  const order = [...next.photos].sort(
    (a, b) => rank(b.id) - rank(a.id) || (worst.get(b.id) ?? 0) - (worst.get(a.id) ?? 0),
  );
  const hidden = crowded(
    order.map(({ at }) => at),
    2 * PHOTO_RADIUS,
  );
  next.photos = order.filter((_, i) => !hidden[i]).reverse();
  next.dots = order.filter((_, i) => hidden[i]);
}

/** Finds places for the numbers of the worst pairs that cover nothing else. */
function placeLabels(
  next: Drawn,
  chosen: ReadonlySet<number>,
  strong: string | null,
  focused: string | null,
  locale: string,
  context: CanvasRenderingContext2D | null,
): void {
  if (context) context.font = FONT;
  const taken: Array<[x: number, y: number, w: number, h: number]> = next.photos.map(({ at }) => [
    ...at,
    2 * PHOTO_RADIUS + 4,
    2 * PHOTO_RADIUS + 4,
  ]);
  let left = LABELS;
  const picked = ({ photos }: PhotoPair) => photos.some((id) => chosen.has(id));
  // The strong pair first, then those of selected photos, then the worst.
  const wanted = [...next.lines].sort(
    (a, b) =>
      Number(b.pair.key === strong) - Number(a.pair.key === strong) ||
      Number(picked(b.pair)) - Number(picked(a.pair)) ||
      (b.pair.error ?? 0) - (a.pair.error ?? 0),
  );
  for (const line of wanted) {
    const isStrong = line.pair.key === strong;
    line.middle = along(line.path, 0.5);
    const isPicked = picked(line.pair);
    const shown =
      line.pair.error !== null && (isStrong || isPicked || (line.pair.poor && left > 0));
    if (!shown && line.pair.key !== focused) continue;
    const text = shown ? `${pixels(line.pair.error!, locale)} px` : "";
    const width = Math.round((context?.measureText(text).width ?? 40) + 18);
    const free = (at: Place) =>
      taken.every(
        ([x, y, w, h]) =>
          Math.abs(at[0] - x) > (w + width) / 2 || Math.abs(at[1] - y) > (h + LABEL_HEIGHT) / 2,
      );
    const places = [0.5, 0.4, 0.6, 0.3, 0.7, 0.22, 0.78].map((share) => along(line.path, share));
    const room = places.find(free);
    const at = room ?? places[0];
    line.middle = at;
    // A number that would lie on another mark waits for the pointer.
    if (!shown || (!room && !isStrong)) continue;
    if (!isStrong && !isPicked) left -= 1;
    taken.push([...at, width, LABEL_HEIGHT]);
    next.labels.push({ pair: line.pair, text, at, width });
  }
}

const FONT = '600 12.5px "Inter Variable", Inter, sans-serif';

function paint(
  context: CanvasRenderingContext2D,
  { lines, photos, dots, bad, labels }: Drawn,
  colors: MarkColors,
  view: {
    strong: string | null;
    chosen: ReadonlySet<number>;
    names: ReadonlyMap<number, number>;
  },
): void {
  const { strong, chosen, names } = view;
  // The strong line and the worst ones lie on top.
  const rank = ({ pair }: Line) => (pair.key === strong ? 1e9 : (pair.error ?? 0));
  const some = lines.some(({ pair }) => pair.photos.some((id) => chosen.has(id)));
  for (const { pair, path } of [...lines].sort((a, b) => rank(a) - rank(b))) {
    const own = new Path2D();
    path.forEach(([x, y], i) => (i ? own.lineTo(x, y) : own.moveTo(x, y)));
    const width = 1.5 + Math.min(6, Math.sqrt(pair.points.length) / 2.6);
    const aside = strong ? pair.key !== strong : some && !pair.photos.some((id) => chosen.has(id));
    context.globalAlpha = aside ? 0.4 : 1;
    strokeOver(
      context,
      own,
      pair.key === strong ? width + 1.5 : width,
      pair.poor ? colors.bad : colors.good,
      colors.edge,
    );
  }
  context.globalAlpha = 1;
  const rings = new Path2D();
  for (const { at } of bad) ring(rings, at[0], at[1], 6);
  strokeOver(context, rings, 2.4, colors.bad, colors.edge);

  context.font = FONT;
  context.textAlign = "center";
  context.textBaseline = "middle";
  const small = new Path2D();
  for (const { at } of dots) ring(small, at[0], at[1], DOT_RADIUS);
  context.fillStyle = "#151515";
  context.fill(small);
  strokeOver(context, small, 1.2, colors.good, colors.edge);
  for (const { id, at } of photos) {
    const disc = new Path2D();
    ring(disc, at[0], at[1], PHOTO_RADIUS);
    context.fillStyle = "#151515";
    context.fill(disc);
    strokeOver(
      context,
      disc,
      chosen.has(id) ? 2.4 : 1.4,
      chosen.has(id) ? colors.chosen : colors.good,
      colors.edge,
    );
    context.fillStyle = "#ffffff";
    context.fillText(String(names.get(id) ?? ""), at[0], at[1] + 0.5);
  }
  for (const { pair, text, at, width } of labels) {
    const pill = new Path2D();
    pill.roundRect(at[0] - width / 2, at[1] - LABEL_HEIGHT / 2, width, LABEL_HEIGHT, 12);
    context.strokeStyle = colors.edge;
    context.lineWidth = 3;
    context.stroke(pill);
    context.fillStyle = pair.poor ? colors.bad : colors.good;
    context.fill(pill);
    context.fillStyle = colors.text;
    context.fillText(text, at[0], at[1] + 0.5);
  }
}

function hitAt({ lines, photos, dots, bad, labels }: Drawn, [x, y]: Place): Hit | null {
  const label = labels.find(
    ({ at, width }) => Math.abs(at[0] - x) <= width / 2 && Math.abs(at[1] - y) <= LABEL_HEIGHT / 2,
  );
  if (label) return { pair: label.pair, point: null };
  // From the top down.
  const photo =
    [...photos].reverse().find(({ at }) => Math.hypot(at[0] - x, at[1] - y) <= PHOTO_RADIUS + 2) ??
    dots.find(({ at }) => Math.hypot(at[0] - x, at[1] - y) <= DOT_RADIUS + 3);
  if (photo) return { photo: photo.id };
  const near = bad
    .map((entry) => ({ entry, far: Math.hypot(entry.at[0] - x, entry.at[1] - y) }))
    .sort((a, b) => a.far - b.far)[0];
  if (near && near.far <= 9) {
    const { point } = near.entry;
    const pair = lines.find((line) => line.pair.points.includes(point))?.pair;
    if (pair) return { pair, point };
  }
  let best: PhotoPair | null = null;
  let least = 9;
  for (const { pair, path } of lines) {
    for (let i = 1; i < path.length; i += 1) {
      const far = distanceToLine([x, y], path[i - 1], path[i]);
      if (far >= least) continue;
      least = far;
      best = pair;
    }
  }
  return best && { pair: best, point: null };
}

function distanceToLine([x, y]: Place, a: Place, b: Place): number {
  const [dx, dy] = [b[0] - a[0], b[1] - a[1]];
  const length = dx * dx + dy * dy;
  const t = length ? Math.min(1, Math.max(0, ((x - a[0]) * dx + (y - a[1]) * dy) / length)) : 0;
  return Math.hypot(a[0] + dx * t - x, a[1] + dy * t - y);
}
