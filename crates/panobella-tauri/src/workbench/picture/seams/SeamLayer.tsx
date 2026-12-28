/** What the Seams mode puts over the panorama: the lines between the photos, a
 * ring at the pointer or at the keyboard cursor, and the choice of a photo for
 * the spot that was clicked or painted. Everything that follows the pointer or
 * the picture is placed outside React. */

import React from "react";
import { useAppStoreApi } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { appPreviewImage, revokePreviewUrl } from "../../../runtime";
import { evaluateSeamToolGuard, type SeamStroke } from "../../panoramaEditor/seam/seamTool";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine } from "../../renderer/PeEngine";
import { KeyboardCursor } from "../stage/keyboardCursor";
import type { StageIdle } from "../stage/StageIdle";
import { useLastInput } from "../stage/useLastInput";
import type { Rect } from "../stage/viewport";
import { onNextPreview } from "./nextPreview";
import { borderPath, NO_LABEL } from "./seamLines";
import { useSeamState } from "./seamState";
import { boundsOf, dabsAlong, photoInUse, photosAt, type Point, type Spot } from "./spot";
import { SpotChooser } from "./SpotChooser";
import { drawPatch } from "./spotPicture";
import { spotSizes } from "./spotSizes";
import { TurnOnSeams } from "./TurnOnSeams";
import "./seams.css";

/** A pointer that moves less than this clicks. */
const CLICK_PX = 4;
const FADE_MS = 260;

type Patch = {
  canvas: HTMLCanvasElement;
  box: Rect;
  /** The marks of the project that contain it; null until they do. */
  marks: string | null;
};

export function SeamLayer(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine;
  idle: StageIdle;
  commits: EditorCommits;
}) {
  const tr = useTr();
  const store = useAppStoreApi();
  const { engine, idle, commits, projectState } = props;
  const { project } = projectState;
  const spot = useSeamState((state) => state.spot);
  const size = useSeamState((state) => state.size);
  const [waiting, setWaiting] = React.useState(0);
  const hintId = React.useId();
  const [said, setSaid] = React.useState("");
  const { usual, largest } = spotSizes(project);
  const diameter = Math.min(largest, size ?? usual);
  const marks = project.seam_constraints
    ? (project.seam_constraints.layer.content_hash ?? project.seam_constraints.layer.path)
    : null;
  const guard = evaluateSeamToolGuard({
    seamSetting: project.photometric.seam,
    seamMode: project.photometric.seam_mode,
    imageCount: project.images.length,
    baseWidth: project.editor.output_width,
    baseHeight: project.editor.output_height,
  });

  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const ringRef = React.useRef<HTMLButtonElement | null>(null);
  const areaRef = React.useRef<SVGPathElement | null>(null);
  const linesRef = React.useRef<SVGGElement | null>(null);
  const marksRef = React.useRef<SVGGElement | null>(null);
  const patchesRef = React.useRef<HTMLDivElement | null>(null);
  const chooserRef = React.useRef<HTMLDivElement | null>(null);
  const patches = React.useRef<Patch[]>([]);
  const pending = React.useRef(0);
  const pointer = React.useRef<[number, number] | null>(null);
  const line = React.useRef<Point[] | null>(null);
  const cursor = React.useRef<KeyboardCursor | null>(null);
  const latest = React.useRef({ spot, diameter, largest });
  React.useLayoutEffect(() => {
    latest.current = { spot, diameter, largest };
  });

  const liveDiameter = () => {
    const live = useSeamState.getState().liveSize;
    return live === null ? latest.current.diameter : Math.min(latest.current.largest, live);
  };

  /** Puts everything where it belongs in the picture as it is drawn now. */
  const place = React.useCallback(() => {
    const canvas = engine.canvasElement;
    const affine = engine.baseCanvasAffine();
    if (!canvas || !affine) return;
    const [a, , , d, e, f] = affine;
    const crop = engine.cropOrCanvas;
    const radius = (liveDiameter() / 2) * a;
    const { spot: open } = latest.current;
    const points = line.current ?? open?.points ?? null;
    const drawn = (points?.length ?? 0) > 1;

    linesRef.current?.setAttribute(
      "transform",
      `matrix(${(a * crop.width) / 1000} 0 0 ${(d * crop.height) / 1000} ${e + a * crop.x} ${f + d * crop.y})`,
    );
    const { baseW, baseH } = engine.scene.view;
    marksRef.current?.setAttribute(
      "transform",
      `matrix(${(a * baseW) / 1000} 0 0 ${(d * baseH) / 1000} ${e} ${f})`,
    );

    const ring = ringRef.current;
    if (ring) {
      const at: [number, number] | null =
        points && !drawn
          ? [(points[0].x + 0.5) * a + e, (points[0].y + 0.5) * d + f]
          : (pointer.current ?? cursor.current?.position ?? null);
      const across = Math.max(8, radius * 2);
      if (at) {
        ring.style.setProperty("--x", `${at[0]}px`);
        ring.style.setProperty("--y", `${at[1]}px`);
      }
      ring.style.setProperty("--size", `${across}px`);
      ring.toggleAttribute("data-open", points !== null && !drawn);
    }
    const area = areaRef.current;
    if (area) {
      let path = "";
      if (points && drawn) {
        for (const [i, point] of points.entries()) {
          path += `${i ? "L" : "M"}${((point.x + 0.5) * a + e).toFixed(1)} ${((point.y + 0.5) * d + f).toFixed(1)}`;
        }
      }
      area.setAttribute("d", path);
      area.setAttribute("stroke-width", String(Math.max(2, radius * 2)));
    }
    for (const { canvas: patch, box } of patches.current) {
      patch.style.setProperty("--x", `${box.x * a + e}px`);
      patch.style.setProperty("--y", `${box.y * d + f}px`);
      patch.style.setProperty("--w", `${box.width * a}px`);
      patch.style.setProperty("--h", `${box.height * d}px`);
    }

    const chooser = chooserRef.current;
    if (chooser && open) {
      // Beside the spot, where there is more room, and always whole.
      const box = boundsOf(open, liveDiameter() / 2);
      const left = box.x * a + e;
      const right = left + box.width * a;
      const middle = (box.y + box.height / 2) * d + f;
      const gap = 14;
      const edge = 10;
      const w = chooser.offsetWidth;
      const h = chooser.offsetHeight;
      const roomRight = canvas.clientWidth - right - gap - edge;
      const roomLeft = left - gap - edge;
      let x = roomRight >= w || roomRight >= roomLeft ? right + gap : left - gap - w;
      let y = middle - h / 2;
      if (Math.max(roomRight, roomLeft) < w) {
        // No room on either side: below the spot, or above it.
        const top = box.y * d + f;
        const bottom = top + box.height * d;
        x = (left + right - w) / 2;
        y = bottom + gap + h + edge <= canvas.clientHeight ? bottom + gap : top - gap - h;
      }
      const within = (value: number, length: number) =>
        Math.round(Math.max(edge, Math.min(length - edge, value)));
      chooser.style.setProperty("--x", `${within(x, canvas.clientWidth - w)}px`);
      chooser.style.setProperty("--y", `${within(y, canvas.clientHeight - h)}px`);
    }
  }, [engine]);

  // The seams come with the finished picture, some time after a change.
  const traced = React.useRef<unknown>(undefined);
  React.useEffect(
    () =>
      idle.follow(() => {
        const map = engine.scene.seamLabels;
        if (traced.current !== map) {
          traced.current = map;
          const path = map ? borderPath(map) : "";
          for (const child of linesRef.current?.children ?? []) child.setAttribute("d", path);
        }
        place();
      }),
    [engine, idle, place],
  );
  React.useLayoutEffect(place);
  React.useEffect(
    () =>
      useSeamState.subscribe((state, before) => {
        if (state.liveSize === before.liveSize) return;
        // A slider changes the size: show it.
        ringRef.current?.toggleAttribute("data-sizing", state.liveSize !== null);
        place();
      }),
    [place],
  );
  useLastInput(rootRef);
  // Leaving the mode closes the choice.
  React.useEffect(() => () => void useSeamState.getState().close(), []);

  // The marks of the user, as a line around them.
  React.useEffect(() => {
    const group = marksRef.current;
    const show = (path: string) => {
      for (const child of group?.children ?? []) child.setAttribute("d", path);
    };
    if (marks === null) {
      show("");
      return;
    }
    let active = true;
    let url: string | null = null;
    void appPreviewImage("seam_constraint_get_overlay", { opacity: 1 })
      .then(async (overlay) => {
        url = overlay.url;
        const path = await outlineOf(overlay.url);
        if (active) show(path);
      })
      // The marks still count; only their outline is missing.
      .catch(() => {})
      .finally(() => revokePreviewUrl(url));
    return () => {
      active = false;
    };
  }, [marks]);

  const drop = React.useCallback((gone: (patch: Patch) => boolean, fade: boolean) => {
    patches.current = patches.current.filter((patch) => {
      if (!gone(patch)) return true;
      patch.canvas.toggleAttribute("data-gone", true);
      window.setTimeout(() => patch.canvas.remove(), fade ? FADE_MS : 0);
      return false;
    });
  }, []);
  // Undo takes the new photo away at once.
  React.useEffect(() => {
    if (pending.current === 0) drop((patch) => patch.marks !== marks, false);
  }, [drop, marks]);

  const stops = React.useRef(new Set<() => void>());
  React.useEffect(() => {
    const running = stops.current;
    return () => {
      for (const stop of running) stop();
    };
  }, []);

  const focusCursor = () => ringRef.current?.focus({ preventScroll: true });
  // The chooser had the focus; without it the ring gets it back.
  const wasOpen = React.useRef(false);
  React.useEffect(() => {
    if (wasOpen.current && !spot && document.activeElement === document.body) focusCursor();
    wasOpen.current = spot !== null;
  }, [spot]);

  /** Uses a photo at the open spot; null leaves the choice to the program. */
  const use = async (id: number | null) => {
    const { spot: open } = latest.current;
    if (!open) return;
    const radius = Math.max(1, Math.round(liveDiameter() / 2));
    const dabs = dabsAlong(open.points, radius);
    const drawn = id === null ? null : drawPatch(engine, id, open, dabs, radius);
    const patch: Patch | null = drawn && { ...drawn, marks: null };
    if (patch) {
      patches.current.push(patch);
      patchesRef.current?.append(patch.canvas);
    }
    useSeamState.getState().close();
    focusCursor();
    place();
    const stroke: SeamStroke = { imageId: id ?? 0, erase: id === null, radius, dabs };
    pending.current += 1;
    const done = await commits.seamStroke(stroke);
    pending.current -= 1;
    if (!done) {
      drop((other) => other.canvas === patch?.canvas, false);
      return;
    }
    const layer = store.getState().projectState?.project.seam_constraints?.layer;
    const now = layer ? (layer.content_hash ?? layer.path) : null;
    // The older ones are part of the same marks now.
    patches.current = patches.current.map((other) =>
      other.marks !== null || other.canvas === patch?.canvas ? { ...other, marks: now } : other,
    );
    const number = project.images.findIndex((image) => image.id === id) + 1;
    setSaid(
      id === null
        ? tr("The photo is chosen automatically here again.")
        : tr("Photo {number} is used here now.", { number }),
    );
    setWaiting((count) => count + 1);
    const stop = onNextPreview((failed) => {
      stops.current.delete(stop);
      setWaiting((count) => count - 1);
      if (!failed) drop((other) => other.canvas === patch?.canvas, true);
    });
    stops.current.add(stop);
  };

  const openSpot = (points: Point[]) => {
    if (points.length === 0) return;
    setSaid("");
    useSeamState.getState().open({ points });
  };
  const basePoint = (x: number, y: number): Point | null => {
    const at = engine.canvasPxToBasePx(x, y);
    const { baseW, baseH } = engine.scene.view;
    if (!at || at[1] < 0 || at[1] > baseH || at[0] < 0 || at[0] > baseW) return null;
    return { x: at[0], y: at[1] };
  };
  const begin = (x: number, y: number) => {
    useSeamState.getState().close();
    const at = basePoint(x, y);
    line.current = at ? [at] : [];
    place();
  };
  const extend = (x: number, y: number) => {
    const points = line.current;
    const at = basePoint(x, y);
    if (!points || !at) return;
    const last = points[points.length - 1];
    if (last && last.x === at.x && last.y === at.y) return;
    points.push(at);
  };
  const end = () => {
    const points = line.current ?? [];
    line.current = null;
    openSpot(points);
    place();
  };

  const actions = React.useRef({ begin, extend, end, openSpot, basePoint });
  React.useLayoutEffect(() => {
    actions.current = { begin, extend, end, openSpot, basePoint };
  });
  React.useEffect(() => {
    cursor.current = new KeyboardCursor({
      size: () => ({
        width: engine.canvasElement?.clientWidth ?? 0,
        height: engine.canvasElement?.clientHeight ?? 0,
      }),
      moved: () => {
        pointer.current = null;
        place();
      },
      click: (x, y) => {
        const at = actions.current.basePoint(x, y);
        if (at) actions.current.openSpot([at]);
      },
      begin: (x, y) => actions.current.begin(x, y),
      extend: (x, y) => {
        actions.current.extend(x, y);
        place();
      },
      end: () => actions.current.end(),
    });
    return () => {
      cursor.current = null;
    };
  }, [engine, place]);

  const local = (event: React.PointerEvent): [number, number] => {
    const box = rootRef.current!.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };
  const down = React.useRef<{ x: number; y: number; moved: boolean } | null>(null);
  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    // Space, the other buttons and two fingers move the picture.
    if (event.button !== 0 || engine.panHeld) return;
    event.preventDefault();
    event.stopPropagation();
    const [x, y] = local(event);
    event.currentTarget.setPointerCapture?.(event.pointerId);
    down.current = { x, y, moved: false };
    pointer.current = [x, y];
    cursor.current?.put(x, y);
    focusCursor();
    begin(x, y);
    place();
  };
  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const [x, y] = local(event);
    pointer.current = [x, y];
    const start = down.current;
    if (start) {
      event.stopPropagation();
      if (!start.moved && Math.hypot(x - start.x, y - start.y) >= CLICK_PX) start.moved = true;
      if (start.moved) {
        extend(x, y);
        cursor.current?.put(x, y);
      }
    }
    place();
  };
  const onPointerEnd = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!down.current) return;
    event.stopPropagation();
    down.current = null;
    if (event.type === "pointercancel") {
      line.current = null;
      place();
    } else end();
  };

  const radius = diameter / 2;
  const ids = spot && guard.paintingAllowed ? photosAt(engine.scene, spot, radius) : [];
  const now = spot ? photoInUse(engine.scene, spot) : null;

  return (
    <div
      ref={rootRef}
      className="pw-seams"
      data-testid="seam-layer"
      role="presentation"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerEnd}
      onPointerCancel={onPointerEnd}
      onPointerLeave={() => {
        pointer.current = null;
      }}
    >
      <div ref={patchesRef} className="pw-patches" aria-hidden="true" />
      <svg className="pw-seamlines" aria-hidden="true">
        <g ref={marksRef} data-marks="">
          <path />
          <path />
        </g>
        <g ref={linesRef}>
          <path />
          <path />
        </g>
        <path ref={areaRef} className="pw-area" />
      </svg>
      <button
        ref={ringRef}
        type="button"
        className="pw-ring"
        aria-label={tr("Spot in the panorama")}
        aria-describedby={hintId}
        aria-expanded={spot !== null}
        onKeyDown={(event) => {
          if (!cursor.current?.keyDown(event)) return;
          event.preventDefault();
          event.stopPropagation();
        }}
        onKeyUp={(event) => {
          if (cursor.current?.keyUp(event.key)) event.preventDefault();
        }}
        onBlur={() => cursor.current?.stop()}
      />
      <span id={hintId} className="pw-said">
        {tr(
          "The arrow keys move it. Enter shows the photos for this spot. Hold Space to paint a larger area.",
        )}
      </span>
      {spot ? (
        <SpotChooser
          // A new spot starts from the beginning.
          key={keyOf(spot)}
          rootRef={chooserRef}
          engine={engine}
          idle={idle}
          spot={spot}
          diameter={diameter}
          largest={largest}
          ids={ids}
          now={now}
          images={project.images}
          marked={marks !== null}
          blocked={guard.block ? <TurnOnSeams project={project} commits={commits} primary /> : null}
          onUse={(id) => void use(id)}
          onClose={() => void useSeamState.getState().close()}
          onPlaced={place}
        />
      ) : null}
      {waiting > 0 ? (
        <div className="pw-updating">
          <i className="pw-spin" />
          {tr("Updating the picture…")}
        </div>
      ) : null}
      <span className="pw-said" role="status">
        {said}
      </span>
    </div>
  );
}

const keys = new WeakMap<Spot, number>();
let count = 0;
function keyOf(spot: Spot): number {
  const known = keys.get(spot);
  if (known !== undefined) return known;
  count += 1;
  keys.set(spot, count);
  return count;
}

/** The outline of a picture that is transparent where there are no marks. */
async function outlineOf(url: string): Promise<string> {
  const image = new Image();
  image.src = url;
  await image.decode();
  const scale = Math.min(1, 1200 / image.naturalWidth);
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(image.naturalWidth * scale));
  canvas.height = Math.max(1, Math.round(image.naturalHeight * scale));
  const context = canvas.getContext("2d", { willReadFrequently: true });
  if (!context) return "";
  context.imageSmoothingEnabled = false;
  context.drawImage(image, 0, 0, canvas.width, canvas.height);
  const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
  const labels = new Uint32Array(canvas.width * canvas.height);
  for (let i = 0; i < labels.length; i += 1) {
    const at = i * 4;
    labels[i] =
      data[at + 3] === 0
        ? NO_LABEL
        : // Marks of different photos have different colors.
          0x1000000 + (data[at] << 16) + (data[at + 1] << 8) + data[at + 2];
  }
  return borderPath({ width: canvas.width, height: canvas.height, labels }, true);
}
