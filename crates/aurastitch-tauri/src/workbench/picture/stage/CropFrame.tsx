/** The crop on the stage: the frame, the dark around it, and handles for the
 * keyboard. The pointer goes through to the picture, which knows the same
 * handles. Everything is placed per drawn frame, outside React. */

import React from "react";
import { useTr } from "../../../i18n";
import type { CropRect, PeEngine } from "../../renderer/PeEngine";
import type { CropHandle } from "./cropDrag";

const KEY_COMMIT_MS = 400;

export type CropFrameHandle = { place: (engine: PeEngine) => void };

export function CropFrame(props: {
  engine: PeEngine | null;
  /** Handles and a see-through surrounding; otherwise only the crop shows. */
  editable: boolean;
  dimmed?: boolean;
  onCommit: (crop: CropRect) => Promise<void>;
  handleRef: React.RefObject<CropFrameHandle | null>;
}) {
  const tr = useTr();
  const { engine, editable, onCommit, handleRef } = props;
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const timer = React.useRef<number | null>(null);

  React.useEffect(() => {
    let last = "";
    handleRef.current = {
      place: (drawn) => {
        const root = rootRef.current;
        const canvas = drawn.canvasElement;
        if (!root || !canvas) return;
        const box = drawn.cropRectToCanvas(drawn.cropOrCanvas);
        const w = canvas.clientWidth;
        const h = canvas.clientHeight;
        const [x0, y0, x1, y1] = box
          ? [box[0] * w, box[1] * h, box[2] * w, box[3] * h].map(
              (value) => Math.round(value * 2) / 2,
            )
          : [w, h, w, h];
        const next = `${x0} ${y0} ${x1} ${y1} ${w} ${h}`;
        if (next === last) return;
        last = next;
        root.style.setProperty("--x0", `${x0}px`);
        root.style.setProperty("--y0", `${y0}px`);
        root.style.setProperty("--w", `${x1 - x0}px`);
        root.style.setProperty("--h", `${y1 - y0}px`);
      },
    };
    return () => {
      handleRef.current = null;
    };
  }, [handleRef]);

  React.useEffect(
    () => () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    },
    [],
  );

  const onKeyDown = (event: React.KeyboardEvent, handle: CropHandle) => {
    if (!engine || event.metaKey || event.ctrlKey || event.altKey) return;
    const step = event.shiftKey ? 0.001 : 0.01;
    const dx = event.key === "ArrowRight" ? step : event.key === "ArrowLeft" ? -step : 0;
    const dy = event.key === "ArrowDown" ? step : event.key === "ArrowUp" ? -step : 0;
    if (dx === 0 && dy === 0) return;
    event.preventDefault();
    event.stopPropagation();
    engine.holdFit(true);
    engine.nudgeCrop(handle, dx, dy);
    if (timer.current !== null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      timer.current = null;
      engine.holdFit(false);
      void engine.commitLive(() => onCommit(engine.cropOrCanvas));
    }, KEY_COMMIT_MS);
  };

  const handles: Array<{ id: CropHandle; label: string }> = [
    { id: "move", label: tr("Move the crop") },
    { id: "l", label: tr("Left edge of the crop") },
    { id: "t", label: tr("Upper edge of the crop") },
    { id: "r", label: tr("Right edge of the crop") },
    { id: "b", label: tr("Lower edge of the crop") },
  ];

  return (
    <div
      ref={rootRef}
      className="pw-crop"
      data-editable={editable ? "" : undefined}
      data-dimmed={props.dimmed ? "" : undefined}
    >
      <i className="pw-dim pw-dim-t" />
      <i className="pw-dim pw-dim-l" />
      <i className="pw-dim pw-dim-r" />
      <i className="pw-dim pw-dim-b" />
      {editable ? (
        <div className="pw-cropbox" role="group" aria-label={tr("Crop")}>
          {["tl", "tr", "bl", "br"].map((corner) => (
            <b key={corner} data-at={corner} />
          ))}
          {handles.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              data-at={id}
              aria-label={label}
              title={undefined}
              onKeyDown={(event) => onKeyDown(event, id)}
            />
          ))}
        </div>
      ) : null}
    </div>
  );
}
