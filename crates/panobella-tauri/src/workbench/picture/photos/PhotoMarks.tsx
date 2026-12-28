/** Outlines and numbers of the photos on the stage. They are placed with every
 * drawn frame, outside React. The pointer goes through the outlines to the
 * picture; the numbers are buttons, so the keyboard reaches every photo. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { borderToWorld, imageCenterWorld, worldToStage } from "../../renderer/core/Renderer";
import type { PeEngine } from "../../renderer/PeEngine";
import "./photos.css";

type Photo = ProjectStateResponse["project"]["images"][number];

const KEY_COMMIT_MS = 400;
/** Numbers closer than this would hide each other. */
const BADGE_PX = 26;

export type PhotoMarksHandle = { place: (engine: PeEngine) => void };

const NOBODY: ReadonlySet<number> = new Set();

export function PhotoMarks(props: {
  photos: Photo[];
  selected: ReadonlySet<number>;
  engine: PeEngine | null;
  onPick: (id: number | null, add: boolean) => void;
  handleRef: React.RefObject<PhotoMarksHandle | null>;
}) {
  const tr = useTr();
  const { photos, selected, engine, onPick, handleRef } = props;
  const svgRef = React.useRef<SVGSVGElement | null>(null);
  const badgesRef = React.useRef<HTMLDivElement | null>(null);
  const timer = React.useRef<number | null>(null);

  React.useEffect(() => {
    handleRef.current = {
      place: (drawn) => {
        const svg = svgRef.current;
        const badges = badgesRef.current;
        if (!svg || !badges) return;
        const hovered = drawn.hoveredPhoto;
        const over = hovered === null || selected.has(hovered) ? NOBODY : new Set([hovered]);
        for (const [name, d] of [
          ["all", outlineOf(drawn, null)],
          ["over", outlineOf(drawn, over)],
          ["chosen", outlineOf(drawn, selected)],
        ]) {
          for (const path of svg.querySelectorAll(`[data-set="${name}"]`)) {
            path.setAttribute("d", d);
          }
        }
        placeBadges(drawn, badges);
      },
    };
    engine?.renderer?.requestFrame();
    return () => {
      handleRef.current = null;
    };
  }, [engine, handleRef, photos, selected]);

  const store = React.useCallback(() => {
    if (timer.current === null) return;
    window.clearTimeout(timer.current);
    timer.current = null;
    engine?.holdFit(false);
    engine?.commitPhotos();
  }, [engine]);
  React.useEffect(() => store, [store]);

  const onKeyDown = (event: React.KeyboardEvent, id: number) => {
    if (!engine || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      onPick(id, event.shiftKey);
      return;
    }
    const step = event.shiftKey ? 0.001 : 0.01;
    const dx = event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0;
    const dy = event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0;
    if (dx === 0 && dy === 0) return;
    event.preventDefault();
    event.stopPropagation();
    if (!selected.has(id)) onPick(id, false);
    const ids = selected.has(id) ? [id, ...[...selected].filter((other) => other !== id)] : [id];
    engine.holdFit(true);
    engine.nudgePhotos(ids, dx, dy);
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(store, KEY_COMMIT_MS);
  };

  return (
    <>
      <svg ref={svgRef} className="pw-photo-lines" aria-hidden="true">
        {["all", "over", "chosen"].map((name) => (
          <React.Fragment key={name}>
            <path data-set={name} data-edge="" />
            <path data-set={name} />
          </React.Fragment>
        ))}
      </svg>
      <div
        ref={badgesRef}
        className="pw-photo-badges"
        role="group"
        aria-label={tr("Photos in the picture")}
      >
        {photos.map((photo, index) =>
          photo.enabled ? (
            <button
              key={photo.image.path}
              type="button"
              data-id={photo.id}
              aria-pressed={selected.has(photo.id)}
              aria-label={tr("Photo {number}", { number: index + 1 })}
              aria-keyshortcuts="ArrowLeft ArrowRight ArrowUp ArrowDown"
              title={tr("Photo {number}: drag it or use the arrow keys to move it", {
                number: index + 1,
              })}
              onClick={(event) =>
                onPick(photo.id, event.shiftKey || event.metaKey || event.ctrlKey)
              }
              onKeyDown={(event) => onKeyDown(event, photo.id)}
              onBlur={() => {
                store();
                engine?.hoverPhoto(null);
              }}
              onFocus={() => engine?.hoverPhoto(photo.id)}
              onPointerEnter={() => engine?.hoverPhoto(photo.id)}
              onPointerLeave={() => engine?.hoverPhoto(null)}
            >
              {index + 1}
            </button>
          ) : null,
        )}
      </div>
    </>
  );
}

/** Puts every number on the middle of its photo; those that would lie on each
 * other, as in a bracket, stand side by side. */
function placeBadges(engine: PeEngine, badges: HTMLElement): void {
  const canvas = engine.canvasElement;
  if (!canvas) return;
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  const taken: Array<[number, number]> = [];
  for (const badge of badges.children) {
    if (!(badge instanceof HTMLElement)) continue;
    const photo = engine.scene.getImage(Number(badge.dataset.id));
    const at = photo?.visible
      ? worldToStage(engine.scene, engine.viewModel, imageCenterWorld(photo))
      : null;
    let x = at ? at[0] * w : -1;
    const y = at ? at[1] * h : -1;
    const shown = x >= 0 && x <= w && y >= 0 && y <= h;
    if (shown) {
      while (
        taken.some(([tx, ty]) => Math.abs(tx - x) < BADGE_PX - 1 && Math.abs(ty - y) < BADGE_PX)
      ) {
        x += BADGE_PX;
      }
      taken.push([x, y]);
      badge.style.translate = `${x.toFixed(1)}px ${y.toFixed(1)}px`;
    }
    // Not `hidden`: a number that has the focus must not lose it at the edge.
    badge.toggleAttribute("data-away", !shown);
  }
}

/** The borders of the photos as an SVG path in stage pixels; all of them
 * without a choice. */
export function outlineOf(engine: PeEngine, only: ReadonlySet<number> | null): string {
  const canvas = engine.canvasElement;
  if (!canvas || only?.size === 0) return "";
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  const steps = 12;
  let path = "";
  for (const photo of engine.scene.drawable()) {
    if (only && !only.has(photo.id)) continue;
    let last: number | null = null;
    for (let i = 0; i <= steps * 4; i += 1) {
      const t = (i % steps) / steps;
      const side = Math.floor(i / steps) % 4;
      const [fx, fy] = [
        [t, 0],
        [1, t],
        [1 - t, 1],
        [0, 1 - t],
      ][side];
      const world = borderToWorld(photo, fx, fy);
      const at = world && worldToStage(engine.scene, engine.viewModel, world);
      if (!at) {
        last = null;
        continue;
      }
      // A jump across the canvas is the seam behind the viewer, not a border.
      const joined = last !== null && Math.abs(at[0] - last) < engine.viewModel.scaleU / 2;
      path += `${joined ? "L" : "M"}${(at[0] * w).toFixed(1)} ${(at[1] * h).toFixed(1)}`;
      last = at[0];
    }
  }
  return path;
}
