/** Lies over the panorama while a colour is picked. A click, or the arrow keys
 * and Enter, choose the place. */

import React from "react";
import { useAppStore } from "../../../../app/store";
import { useTr } from "../../../../i18n";
import { errorMessage } from "../../../../lib/errors";
import { appInvoke } from "../../../../runtime";
import type { EditorCommits } from "../../../panoramaEditor/useEditorCommits";
import type { PeEngine } from "../../../renderer/PeEngine";
import { KeyboardCursor } from "../../stage/keyboardCursor";
import { type ColourReading, usePickState } from "./pickState";

export function PickLayer(props: { engine: PeEngine; commits: EditorCommits }) {
  const tr = useTr();
  const { engine, commits } = props;
  const setError = useAppStore((state) => state.setError);
  const tool = usePickState((state) => state.tool);
  const ringRef = React.useRef<HTMLButtonElement | null>(null);
  const cursor = React.useRef<KeyboardCursor | null>(null);
  const down = React.useRef<[number, number] | null>(null);

  const pick = async (x: number, y: number) => {
    const at = placeInOutput(engine, x, y);
    if (!at || usePickState.getState().busy) return;
    const [u, v] = at;
    usePickState.setState({ busy: true });
    if (tool === "grey") {
      const state = await commits.run("project_apply_white_balance_dropper", { u, v });
      usePickState.setState({ busy: false });
      if (state) usePickState.getState().setTool(null);
      return;
    }
    try {
      const reading = await appInvoke<ColourReading>("sample_pixel_color", { u, v });
      usePickState.setState({ reading });
    } catch (error) {
      setError(errorMessage(error));
    }
    usePickState.setState({ busy: false });
  };
  const latest = React.useRef(pick);
  React.useEffect(() => {
    latest.current = pick;
  });

  React.useEffect(() => {
    const put = (x: number, y: number) => {
      ringRef.current?.style.setProperty("--x", `${x}px`);
      ringRef.current?.style.setProperty("--y", `${y}px`);
    };
    const canvas = engine.canvasElement;
    const keys = new KeyboardCursor({
      size: () => ({ width: canvas?.clientWidth ?? 0, height: canvas?.clientHeight ?? 0 }),
      moved: put,
      click: (x, y) => void latest.current(x, y),
      begin: () => {},
      extend: () => {},
      end: () => {},
    });
    cursor.current = keys;
    put(...keys.position);
    return () => {
      cursor.current = null;
    };
  }, [engine]);

  if (tool === null) return null;
  return (
    <div
      className="pw-pick"
      data-testid="pick-layer"
      role="presentation"
      onPointerDown={(event) => {
        if (event.button !== 0 || engine.panHeld) return;
        event.stopPropagation();
        down.current = [event.clientX, event.clientY];
      }}
      onPointerUp={(event) => {
        const start = down.current;
        down.current = null;
        if (!start) return;
        event.stopPropagation();
        const box = event.currentTarget.getBoundingClientRect();
        void pick(event.clientX - box.left, event.clientY - box.top);
      }}
    >
      <button
        ref={ringRef}
        type="button"
        className="pw-ring"
        aria-label={tr("Place in the panorama")}
        title={tr("The arrow keys move it, Enter reads the colour.")}
        onKeyDown={(event) => {
          if (event.key === " " || !cursor.current?.keyDown(event)) return;
          event.preventDefault();
          event.stopPropagation();
        }}
      />
    </div>
  );
}

/** A place on the stage as the backend counts it: 0 to 1 over the crop. Null
 * outside of it. */
export function placeInOutput(engine: PeEngine, x: number, y: number): [number, number] | null {
  const base = engine.canvasPxToBasePx(x, y);
  if (!base) return null;
  const crop = engine.cropOrCanvas;
  const u = (base[0] + 0.5 - crop.x) / Math.max(1, crop.width - 1);
  const v = (base[1] + 0.5 - crop.y) / Math.max(1, crop.height - 1);
  if (u < 0 || v < 0 || u > 1 || v > 1) return null;
  return [u, v];
}
