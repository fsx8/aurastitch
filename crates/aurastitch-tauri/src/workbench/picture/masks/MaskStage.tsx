/** The photo whose mask is painted, over the panorama. The pointer, the zoom
 * and the paint work outside React; one gesture is one step to undo. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { appPreviewImage, revokePreviewUrl } from "../../../runtime";
import { buildRectFromPoints, toImageCoord } from "../../panoramaEditor/masking/geometry";
import {
  createMaskStrokeAccumulator,
  maskStrokePayload,
  type MaskStrokeAccumulator,
} from "../../panoramaEditor/masking/maskStrokeTool";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { KeyboardCursor } from "../stage/keyboardCursor";
import type { StageView } from "../stage/stageView";
import { useLastInput } from "../stage/useLastInput";
import { usePhotoThumb } from "../strip/usePhotoThumb";
import { MaskRaster } from "./maskRaster";
import { brushSizes, paintOf, useMaskState } from "./maskState";
import { loadPhotoPreview } from "./photoPreview";
import { PhotoView } from "./photoView";
import "./masks.css";

type Photo = ProjectStateResponse["project"]["images"][number];

export function MaskStage(props: {
  photo: Photo;
  number: number;
  /** Changes with every change of the mask; null without a mask. */
  stored: string | null;
  /** Areas of this photo without points. */
  areas: Array<{ x: number; y: number; w: number; h: number }>;
  commits: EditorCommits;
  /** For the keys that zoom and move the picture. */
  onView: (view: StageView | null) => void;
}) {
  const tr = useTr();
  const { photo, stored, commits, onView } = props;
  const { path } = photo.image;
  const paint = useMaskState((state) => state.paint);
  const tool = useMaskState((state) => state.tool);
  const suggestion = useMaskState((state) => state.suggestion);
  const tint = useMaskState((state) => state.tint);
  const thumb = usePhotoThumb({ id: photo.id, path });
  const [preview, setPreview] = React.useState<{ path: string; url: string } | null>(null);
  const [size, setSize] = React.useState<{ width: number; height: number } | null>(null);
  const [failed, setFailed] = React.useState(false);
  const [filling, setFilling] = React.useState(false);
  const [readAgain, setReadAgain] = React.useState(0);

  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const stageRef = React.useRef<HTMLDivElement | null>(null);
  const photoRef = React.useRef<HTMLDivElement | null>(null);
  const hideRef = React.useRef<HTMLCanvasElement | null>(null);
  const keepRef = React.useRef<HTMLCanvasElement | null>(null);
  const ringRef = React.useRef<HTMLButtonElement | null>(null);
  const drawnRef = React.useRef<SVGRectElement | null>(null);
  const raster = React.useRef<MaskRaster | null>(null);
  const cursor = React.useRef<KeyboardCursor | null>(null);
  const pointer = React.useRef<[number, number] | null>(null);
  const stroke = React.useRef<{
    accumulator: MaskStrokeAccumulator;
    channels: Array<0 | 1>;
    paint: (x: number, y: number) => void;
  } | null>(null);
  const corner = React.useRef<{ x: number; y: number } | null>(null);
  /** Strokes that are on their way to the project. */
  const pending = React.useRef(0);
  /** The stored mask that the strokes on screen have made. It looks the same,
   * so it is not read again. */
  const painted = React.useRef<string | null>(null);
  const sizeRef = React.useRef(size);
  React.useLayoutEffect(() => {
    sizeRef.current = size;
  });

  const diameter = () => {
    const photoSize = sizeRef.current;
    if (!photoSize) return 0;
    const { liveSize, size: chosen } = useMaskState.getState();
    const { usual, largest } = brushSizes(photoSize);
    return Math.min(largest, liveSize ?? chosen ?? usual);
  };

  const viewRef = React.useRef<PhotoView | null>(null);
  const place = React.useCallback(() => {
    const view = viewRef.current;
    const element = photoRef.current;
    const ring = ringRef.current;
    if (!view || !element || !ring) return;
    element.style.setProperty("--x", `${view.x}px`);
    element.style.setProperty("--y", `${view.y}px`);
    element.style.setProperty("--w", `${view.photo.width * view.scale}px`);
    element.style.setProperty("--h", `${view.photo.height * view.scale}px`);
    const at = pointer.current ?? cursor.current?.position;
    if (at) {
      ring.style.setProperty("--x", `${at[0]}px`);
      ring.style.setProperty("--y", `${at[1]}px`);
    }
    const plain = useMaskState.getState().tool !== "brush";
    ring.style.setProperty("--size", `${plain ? 12 : Math.max(8, diameter() * view.scale)}px`);
  }, []);
  useLastInput(rootRef);

  // The size comes with the first picture, the sharp one follows.
  React.useEffect(() => {
    let active = true;
    void loadPhotoPreview(path, photo.id).then(async (image) => {
      if (!active) return;
      if (!image) {
        setFailed(true);
        return;
      }
      setFailed(false);
      setSize((before) =>
        before?.width === image.width && before.height === image.height
          ? before
          : { width: image.width, height: image.height },
      );
      const decoded = new Image();
      decoded.src = image.url;
      await decoded.decode?.().catch(() => {});
      if (active) setPreview({ path, url: image.url });
    });
    return () => {
      active = false;
    };
  }, [path, photo.id]);

  // Zoom and place.
  React.useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!stage || !size) return;
    const view = new PhotoView(place);
    view.canvasElement = stage;
    view.photo = size;
    viewRef.current = view;
    view.resetView();
    onView(view);
    const observer = new ResizeObserver(() => view.resized());
    observer.observe(stage);
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const lines = event.deltaMode === 1 ? 16 : 1;
      const notch = event.deltaX === 0 && Math.abs(event.deltaY) >= 100;
      if (event.ctrlKey || event.metaKey || notch || event.deltaMode === 1) {
        const box = stage.getBoundingClientRect();
        const speed = event.ctrlKey ? 0.01 : 0.002;
        const step = Math.min(0.4, Math.max(-0.4, -event.deltaY * lines * speed));
        view.zoomAt(event.clientX - box.left, event.clientY - box.top, Math.exp(step));
      } else view.panBy(event.deltaX * lines, event.deltaY * lines);
    };
    stage.addEventListener("wheel", wheel, { passive: false });
    return () => {
      observer.disconnect();
      stage.removeEventListener("wheel", wheel);
      viewRef.current = null;
      onView(null);
    };
  }, [onView, place, size]);

  React.useLayoutEffect(() => {
    const [hide, keep] = [hideRef.current, keepRef.current];
    if (!hide || !keep || !size) return;
    const tokens = getComputedStyle(hide);
    raster.current = new MaskRaster([hide, keep], size, [
      tokens.getPropertyValue("--pw-mask-hide") || "#ff0000",
      tokens.getPropertyValue("--pw-mask-keep") || "#00ff00",
    ]);
  }, [size]);

  // The stored mask, after every change that was not painted here just now.
  const shownFor = React.useRef<string | null>(null);
  React.useEffect(() => {
    const target = raster.current;
    if (!size || !target) return;
    if (stored === null) {
      painted.current = null;
      if (pending.current === 0) target.clear();
      shownFor.current = path;
      return;
    }
    let active = true;
    let url: string | null = null;
    if (shownFor.current !== path) target.clear();
    // Later, because the answer to a stroke arrives just after this.
    const timer = window.setTimeout(() => {
      if (painted.current === stored) return;
      painted.current = null;
      void appPreviewImage("mask_get_overlay", { image_id: photo.id, opacity: 1 })
        .then(async (overlay) => {
          url = overlay.url;
          const image = new Image();
          image.src = overlay.url;
          await image.decode();
          // Newer paint is on screen; its mask will come.
          if (!active || pending.current > 0 || stroke.current) return;
          target.show(image);
          shownFor.current = path;
        })
        .catch(() => {})
        .finally(() => {
          revokePreviewUrl(url);
          if (active) setFilling(false);
        });
    });
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [path, photo.id, readAgain, size, stored]);

  React.useEffect(
    () =>
      useMaskState.subscribe((state, before) => {
        if (state.liveSize !== before.liveSize) {
          ringRef.current?.toggleAttribute("data-sizing", state.liveSize !== null);
        }
        place();
      }),
    [place],
  );

  const pixel = (x: number, y: number) => {
    const view = viewRef.current;
    const photoSize = sizeRef.current;
    if (!view || !photoSize) return null;
    const { cx, cy } = toImageCoord({
      clientX: x,
      clientY: y,
      rectLeft: view.x,
      rectTop: view.y,
      rectWidth: photoSize.width * view.scale,
      rectHeight: photoSize.height * view.scale,
      imageWidth: photoSize.width,
      imageHeight: photoSize.height,
    });
    return { x: cx, y: cy };
  };
  const outside = (x: number, y: number, margin: number) => {
    const view = viewRef.current;
    const photoSize = sizeRef.current;
    if (!view || !photoSize) return true;
    const [u, v] = view.pixelAt(x, y);
    return (
      u < -margin || v < -margin || u > photoSize.width + margin || v > photoSize.height + margin
    );
  };

  /** Sends the same edit for each channel, as one step. */
  const send = async (command: string, edits: Array<Record<string, unknown>>) => {
    if (edits.length === 0) return;
    pending.current += 1;
    const state =
      edits.length === 1
        ? await commits.run(command, edits[0])
        : await commits.batch(edits.map((edit) => [command, edit]));
    pending.current -= 1;
    if (state) {
      if (command === "mask_draw_brush_stroke") {
        painted.current = state.project.masks?.[String(photo.id)]?.path ?? null;
      }
      return;
    }
    // What was painted is not in the project.
    painted.current = null;
    setFilling(false);
    setReadAgain((count) => count + 1);
  };

  const begin = (x: number, y: number) => {
    const state = useMaskState.getState();
    const target = raster.current;
    const at = pixel(x, y);
    if (!target || !at) return;
    if (state.tool === "points") {
      if (!outside(x, y, 0)) corner.current = at;
      return;
    }
    const wanted = paintOf(state.paint, state.strength);
    // Nothing to erase in a channel that is empty.
    const channels =
      wanted.value === 0 ? wanted.channels.filter((c) => target.used[c]) : wanted.channels;
    if (state.tool === "fill") {
      if (outside(x, y, 0) || channels.length === 0) return;
      setFilling(true);
      void send(
        "mask_fill",
        channels.map((channel) => ({
          image_id: photo.id,
          cx: at.x,
          cy: at.y,
          channel,
          value: wanted.value,
          hardness: state.hardness,
        })),
      );
      return;
    }
    const radius = Math.max(1, Math.round(diameter() / 2));
    if (outside(x, y, radius)) return;
    const brush = { radius, value: wanted.value, hardness: state.hardness };
    stroke.current = {
      channels,
      accumulator: createMaskStrokeAccumulator({
        imageId: photo.id,
        channel: channels[0] ?? 0,
        ...brush,
      }),
      paint: (px, py) => {
        for (const channel of channels) target.dab(channel, brush, { x: px, y: py });
      },
    };
    stroke.current.accumulator.add(at.x, at.y, stroke.current.paint);
  };
  const extend = (x: number, y: number) => {
    const at = pixel(x, y);
    if (!at) return;
    if (corner.current) {
      const rect = buildRectFromPoints(corner.current, at);
      const drawn = drawnRef.current;
      drawn?.setAttribute("x", String(rect.x));
      drawn?.setAttribute("y", String(rect.y));
      drawn?.setAttribute("width", String(rect.w));
      drawn?.setAttribute("height", String(rect.h));
      return;
    }
    stroke.current?.accumulator.add(at.x, at.y, stroke.current.paint);
  };
  const end = (x: number, y: number) => {
    const start = corner.current;
    corner.current = null;
    if (start) {
      drawnRef.current?.setAttribute("width", "0");
      const at = pixel(x, y);
      if (!at) return;
      const rect = buildRectFromPoints(start, at);
      // A click alone is no area.
      if (rect.w < 8 || rect.h < 8) return;
      void commits.run("project_set_cp_exclusion_rects", {
        image_id: photo.id,
        rects: [...props.areas, rect],
      });
      return;
    }
    const done = stroke.current;
    stroke.current = null;
    const finished = done?.accumulator.stroke();
    if (!done || !finished) return;
    void send(
      "mask_draw_brush_stroke",
      done.channels.map((channel) => maskStrokePayload({ ...finished, channel })),
    );
  };
  /** Forgets a gesture that the system took away. */
  const cancel = () => {
    corner.current = null;
    drawnRef.current?.setAttribute("width", "0");
    if (!stroke.current) return;
    stroke.current = null;
    setReadAgain((count) => count + 1);
    if (stored === null) raster.current?.clear();
  };

  const actions = React.useRef({ begin, extend, end });
  React.useLayoutEffect(() => {
    actions.current = { begin, extend, end };
  });
  React.useEffect(() => {
    const keys = new KeyboardCursor({
      size: () => ({
        width: stageRef.current?.clientWidth ?? 0,
        height: stageRef.current?.clientHeight ?? 0,
      }),
      moved: () => {
        pointer.current = null;
        place();
      },
      click: (x, y) => {
        // Two corners make an area; one click does nothing there.
        if (useMaskState.getState().tool === "points") return;
        actions.current.begin(x, y);
        actions.current.end(x, y);
      },
      begin: (x, y) => actions.current.begin(x, y),
      extend: (x, y) => actions.current.extend(x, y),
      end: () => actions.current.end(...keys.position),
    });
    cursor.current = keys;
    return () => {
      cursor.current = null;
    };
  }, [place]);

  const local = (event: PointerEvent | React.PointerEvent): [number, number] => {
    const box = rootRef.current!.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };
  const gesture = React.useRef<{ pan: boolean; x: number; y: number } | null>(null);
  const showPan = (state: string) => {
    if (rootRef.current) rootRef.current.dataset.cursor = state;
  };
  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    const view = viewRef.current;
    if (!view) return;
    const pan = view.panHeld || event.button === 1 || event.button === 2;
    if (!pan && event.button !== 0) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const [x, y] = local(event);
    gesture.current = { pan, x, y };
    if (pan) {
      showPan("panning");
      return;
    }
    pointer.current = [x, y];
    cursor.current?.put(x, y);
    ringRef.current?.focus({ preventScroll: true });
    begin(x, y);
    place();
  };
  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const [x, y] = local(event);
    pointer.current = [x, y];
    const running = gesture.current;
    if (running?.pan) {
      viewRef.current?.panBy(running.x - x, running.y - y);
      running.x = x;
      running.y = y;
      return;
    }
    if (running) {
      // Fast movements arrive as several points in one event.
      const steps = event.nativeEvent.getCoalescedEvents?.() ?? [];
      for (const step of steps.length > 0 ? steps : [event.nativeEvent]) extend(...local(step));
      cursor.current?.put(x, y);
    }
    place();
  };
  const onPointerEnd = (event: React.PointerEvent<HTMLDivElement>) => {
    const running = gesture.current;
    gesture.current = null;
    if (!running) return;
    if (running.pan) showPan(viewRef.current?.panHeld ? "pan" : "");
    else if (event.type === "pointercancel") cancel();
    else end(...local(event));
  };

  const sharp = preview?.path === path ? preview.url : thumb;
  return (
    <div
      ref={rootRef}
      className="pw-maskstage"
      data-testid="mask-stage"
      data-tool={tool}
      data-paint={paint}
      role="presentation"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerEnd}
      onPointerCancel={onPointerEnd}
      onPointerLeave={() => {
        pointer.current = null;
      }}
      onContextMenu={(event) => event.preventDefault()}
    >
      <div ref={stageRef} className="pw-maskfield">
        <div ref={photoRef} className="pw-maskphoto" data-ready={size ? "" : undefined}>
          {sharp ? (
            <img
              src={sharp}
              alt={tr("Photo {number}", { number: props.number })}
              draggable={false}
            />
          ) : null}
          <MaskTint value={tint}>
            <canvas ref={hideRef} data-testid="mask-hidden" />
            <canvas ref={keepRef} data-testid="mask-kept" />
          </MaskTint>
          {suggestion?.photo === photo.id ? (
            <img className="pw-suggested" src={suggestion.url} alt={tr("Suggested mask")} />
          ) : null}
          {size ? (
            <svg
              viewBox={`0 0 ${size.width} ${size.height}`}
              preserveAspectRatio="none"
              aria-hidden="true"
            >
              {props.areas.map((area, index) => (
                <rect key={index} x={area.x} y={area.y} width={area.w} height={area.h} />
              ))}
              <rect ref={drawnRef} width="0" height="0" />
            </svg>
          ) : null}
        </div>
      </div>
      <MaskRing ringRef={ringRef} cursor={cursor} />
      {failed ? (
        <p className="pw-maskfailed">{tr("This photo cannot be read. Is its file still there?")}</p>
      ) : null}
      {filling || (!sharp && !failed) ? (
        <div className="pw-updating">
          <i className="pw-spin" />
          {filling ? tr("Filling…") : tr("Opening the photo…")}
        </div>
      ) : null}
    </div>
  );
}

/** How strongly the mask covers the photo; set without a style attribute. */
function MaskTint(props: { value: number; children: React.ReactNode }) {
  const ref = React.useRef<HTMLDivElement | null>(null);
  React.useLayoutEffect(() => {
    ref.current?.style.setProperty("--tint", String(props.value));
  }, [props.value]);
  return (
    <div ref={ref} className="pw-masktint">
      {props.children}
    </div>
  );
}

function MaskRing(props: {
  ringRef: React.RefObject<HTMLButtonElement | null>;
  cursor: React.RefObject<KeyboardCursor | null>;
}) {
  const tr = useTr();
  const hintId = React.useId();
  const { cursor } = props;
  return (
    <>
      <button
        ref={props.ringRef}
        type="button"
        className="pw-ring"
        aria-label={tr("Brush on the photo")}
        aria-describedby={hintId}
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
        {tr("The arrow keys move it. Enter paints one dab. Hold Space to paint while it moves.")}
      </span>
    </>
  );
}
