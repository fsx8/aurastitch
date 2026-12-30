/** The photos that show a spot, as small pictures beside it. */

import React from "react";
import { createPortal } from "react-dom";
import { useAppStoreApi } from "../../../app/store";
import type { ProjectImageV1 } from "../../../app/types";
import { useTr } from "../../../i18n";
import { appPreviewImages, revokePreviewUrl } from "../../../runtime";
import type { PeEngine } from "../../renderer/PeEngine";
import { LiveSlider } from "../controls/LiveSlider";
import { moveChoice } from "../controls/Segmented";
import { CloseIcon } from "../icons";
import { usePictureState } from "../pictureState";
import type { StageIdle } from "../stage/StageIdle";
import { useSeamState } from "./seamState";
import { pictureOf, type Spot } from "./spot";
import { drawPhotos, isCoarse } from "./spotPicture";

/** Side of a small picture in pixels, and how much around the spot it shows;
 * the second is the same in the backend. */
const PICTURE_PX = 208;
const MARGIN = 1.25;
const HOVER_PREVIEW_MS = 1000;
const LOUPE_MAX_PX = 1000;

export function SpotChooser(props: {
  rootRef: React.RefObject<HTMLDivElement | null>;
  engine: PeEngine;
  idle: StageIdle;
  spot: Spot;
  diameter: number;
  largest: number;
  /** The photos that show the spot, best first. */
  ids: number[];
  /** The one that is used there now, if that is known. */
  now: number | null;
  images: ProjectImageV1[];
  /** There are marks that "Automatic" could take away here. */
  marked: boolean;
  /** Stands in place of the photos while a choice would have no effect. */
  blocked: React.ReactNode;
  onUse: (id: number | null) => void;
  onClose: () => void;
  /** The size of the chooser may have changed. */
  onPlaced: () => void;
}) {
  const tr = useTr();
  const store = useAppStoreApi();
  const { engine, idle, spot, diameter, now, rootRef, onPlaced } = props;
  const blocked = props.blocked !== null;
  // Photos in the order of the strip are easier to find again.
  const order = new Map(props.images.map((image, index) => [image.id, index]));
  const ids = [...props.ids].sort((a, b) => (order.get(a) ?? 0) - (order.get(b) ?? 0));
  const key = ids.join();
  const tiles = React.useRef(new Map<number, HTMLCanvasElement>());
  const sharpImages = React.useRef(new Map<number, HTMLImageElement>());
  const loupeCanvas = React.useRef<HTMLCanvasElement | null>(null);
  const hoverTimer = React.useRef<number | null>(null);
  const [previewId, setPreviewId] = React.useState<number | null>(null);
  const [loading, setLoading] = React.useState(!engine.renderer);

  const clearHover = React.useCallback(() => {
    if (hoverTimer.current !== null) {
      window.clearTimeout(hoverTimer.current);
      hoverTimer.current = null;
    }
    setPreviewId(null);
  }, []);

  React.useEffect(() => () => clearHover(), [clearHover]);

  const startHover = (id: number) => {
    if (hoverTimer.current !== null) window.clearTimeout(hoverTimer.current);
    hoverTimer.current = window.setTimeout(() => {
      hoverTimer.current = null;
      setPreviewId(id);
    }, HOVER_PREVIEW_MS);
  };

  const draw = React.useCallback(
    (size: number) => {
      const { x, y, radius } = pictureOf(spot, size / 2);
      const reach = radius * MARGIN;
      drawPhotos(
        engine,
        [...tiles.current].map(([id, target]) => ({
          target,
          id,
          shown: { x: x + 0.5 - reach, y: y + 0.5 - reach, width: 2 * reach, height: 2 * reach },
        })),
      );
    },
    [engine, spot],
  );

  // The photos on the graphics card give the pictures at once. Where they are
  // too coarse for a small spot, sharp ones from the files follow.
  React.useLayoutEffect(() => {
    draw(diameter);
    onPlaced();
  }, [draw, diameter, key, onPlaced]);
  React.useEffect(() => {
    if (blocked || key === "") return;
    let active = true;
    let sharp = false;
    const place = pictureOf(spot, diameter / 2);
    const wanted = key.split(",").map(Number);
    const redraw = idle.subscribe(() => {
      if (!sharp) draw(diameter);
    });
    const coarse =
      !engine.renderer || wanted.some((id) => isCoarse(engine, id, place, PICTURE_PX / MARGIN));
    if (!coarse) {
      setLoading(false);
      return redraw;
    }
    setLoading(true);
    const timer = window.setTimeout(() => {
      appPreviewImages<{ image_ids: number[] }>("seam_spot_candidates", place)
        .then(async ({ urls, image_ids }) => {
          const pictures = await Promise.all(
            urls.map(async (url) => {
              const image = new Image();
              image.src = url;
              await image.decode().catch(() => {});
              revokePreviewUrl(url);
              return image;
            }),
          );
          if (!active) return;
          sharp = true;
          sharpImages.current.clear();
          for (const [index, id] of image_ids.entries()) {
            const context = tiles.current.get(id)?.getContext("2d");
            const picture = pictures[index];
            if (!picture?.naturalWidth) continue;
            sharpImages.current.set(id, picture);
            if (!context) continue;
            context.clearRect(0, 0, PICTURE_PX, PICTURE_PX);
            context.drawImage(picture, 0, 0, PICTURE_PX, PICTURE_PX);
          }
        })
        // The coarse pictures are still there and good enough to choose.
        .catch(() => {})
        .finally(() => {
          if (active) setLoading(false);
        });
    }, 120);
    return () => {
      active = false;
      window.clearTimeout(timer);
      redraw();
    };
  }, [blocked, diameter, draw, engine, idle, key, spot]);

  // The first other photo is what most people want next.
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const preferred = props.ids.find((id) => id !== now) ?? ids[0] ?? null;
  const [focused, setFocused] = React.useState<number | null>(null);
  const stop = focused !== null && ids.includes(focused) ? focused : preferred;
  const first = React.useRef(true);
  React.useEffect(() => {
    if (!first.current) return;
    first.current = false;
    const target =
      listRef.current?.querySelector<HTMLElement>('[tabindex="0"]') ??
      rootRef.current?.querySelector<HTMLElement>(".pw-primary") ??
      rootRef.current?.querySelector<HTMLElement>("button");
    target?.focus({ preventScroll: true });
  }, [rootRef]);

  // What happens on the chooser does not reach the picture below it.
  React.useEffect(() => {
    const root = rootRef.current;
    const keep = (event: Event) => event.stopPropagation();
    const kinds = ["wheel", "pointerdown", "pointermove", "pointerup"];
    for (const kind of kinds) root?.addEventListener(kind, keep, { passive: true });
    return () => {
      for (const kind of kinds) root?.removeEventListener(kind, keep);
    };
  }, [rootRef]);

  const frame = React.useRef(0);
  React.useEffect(() => () => cancelAnimationFrame(frame.current), []);
  const live = (size: number) => {
    useSeamState.getState().setLiveSize(size);
    cancelAnimationFrame(frame.current);
    frame.current = requestAnimationFrame(() => draw(size));
  };

  // Draw the enlarged hover preview at up to 80% of the viewport (capped at 1000 px).
  const loupePx = Math.max(
    PICTURE_PX,
    Math.min(
      LOUPE_MAX_PX,
      Math.round(Math.min(window.innerHeight || 900, window.innerWidth || 1200) * 0.8),
    ),
  );
  React.useLayoutEffect(() => {
    const canvas = loupeCanvas.current;
    if (previewId === null || !canvas) return;
    canvas.width = loupePx;
    canvas.height = loupePx;
    if (engine.renderer) {
      const { x, y, radius } = pictureOf(spot, diameter / 2);
      const reach = radius * MARGIN;
      drawPhotos(engine, [
        {
          target: canvas,
          id: previewId,
          shown: { x: x + 0.5 - reach, y: y + 0.5 - reach, width: 2 * reach, height: 2 * reach },
        },
      ]);
      return;
    }
    const ctx = canvas.getContext("2d");
    const source = sharpImages.current.get(previewId) ?? tiles.current.get(previewId);
    if (ctx && source) {
      ctx.clearRect(0, 0, loupePx, loupePx);
      ctx.drawImage(source, 0, 0, loupePx, loupePx);
    }
  }, [diameter, engine, loupePx, previewId, spot]);

  const others = ids.filter((id) => id !== now).length;
  return (
    <div
      ref={rootRef}
      className="pw-chooser"
      role="dialog"
      tabIndex={-1}
      aria-label={tr("Take this spot from")}
      aria-busy={loading && !blocked}
    >
      <header>
        <h2>{tr("Take this spot from")}</h2>
        {loading && !blocked ? <i className="pw-spin" /> : null}
        <button
          type="button"
          className="pw-icon"
          aria-label={tr("Close")}
          title={tr("Close")}
          onClick={props.onClose}
        >
          <CloseIcon />
        </button>
      </header>
      {blocked ? (
        <div className="pw-chooser-blocked">{props.blocked}</div>
      ) : (
        <>
          {ids.length > 0 ? (
            <div
              ref={listRef}
              role="group"
              className="pw-choices"
              data-many={ids.length > 3 ? "" : undefined}
            >
              {ids.map((id) => {
                const number = (order.get(id) ?? 0) + 1;
                const current = id === now;
                return (
                  <button
                    key={id}
                    type="button"
                    tabIndex={id === stop ? 0 : -1}
                    aria-current={current ? "true" : undefined}
                    onFocus={() => setFocused(id)}
                    onMouseEnter={() => startHover(id)}
                    onMouseLeave={clearHover}
                    onClick={() => {
                      clearHover();
                      props.onUse(id);
                    }}
                    onKeyDown={(event) => {
                      const next = moveChoice(event, ids.length, ids.indexOf(id));
                      if (next !== null) listRef.current?.querySelectorAll("button")[next]?.focus();
                    }}
                  >
                    <canvas
                      ref={(canvas) => {
                        if (!canvas) return;
                        const kept = tiles.current;
                        kept.set(id, canvas);
                        return () => {
                          kept.delete(id);
                        };
                      }}
                      width={PICTURE_PX}
                      height={PICTURE_PX}
                    />
                    <span>
                      {current
                        ? tr("Photo {number}, now", { number })
                        : tr("Photo {number}", { number })}
                    </span>
                  </button>
                );
              })}
            </div>
          ) : null}
          {others === 0 ? (
            <>
              <p>
                {ids.length === 0
                  ? tr("No photo shows enough of this spot. Try a smaller one.")
                  : tr("No other photo shows this spot.")}
              </p>
              {ids.length === 1 ? (
                <button
                  type="button"
                  className="pw-link"
                  onClick={() => {
                    clearHover();
                    store.getState().setSelectedImageIds(new Set([ids[0]]));
                    usePictureState.getState().setSeamScope("photo");
                    props.onClose();
                  }}
                >
                  {tr("Mask in Photo {number}", { number: (order.get(ids[0]) ?? 0) + 1 })}
                </button>
              ) : null}
            </>
          ) : null}
          <LiveSlider
            label={tr("Size of the spot")}
            unit=" px"
            value={diameter}
            min={10}
            max={props.largest}
            step={2}
            onLive={live}
            onCommit={(size) => useSeamState.getState().setSize(size)}
          />
          {props.marked ? (
            <button type="button" className="pw-link" onClick={() => props.onUse(null)}>
              {tr("Choose automatically here again")}
            </button>
          ) : null}
        </>
      )}
      {previewId !== null && typeof document !== "undefined"
        ? createPortal(
            <div className="pw-spot-loupe" role="presentation" aria-hidden="true">
              <canvas ref={loupeCanvas} />
              <span>
                {previewId === now
                  ? tr("Photo {number}, now", { number: (order.get(previewId) ?? 0) + 1 })
                  : tr("Photo {number}", { number: (order.get(previewId) ?? 0) + 1 })}
              </span>
            </div>,
            document.body,
          )
        : null}
    </div>
  );
}
