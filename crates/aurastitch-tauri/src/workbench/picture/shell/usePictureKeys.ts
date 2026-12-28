import React from "react";
import { shouldIgnoreGlobalShortcut } from "../../../shortcuts/keys";
import type { PeEngine } from "../../renderer/PeEngine";
import { usePictureState } from "../pictureState";
import { MODES } from "../registry";

/** Keys of the Picture window. They run before the commands of the app, whose
 * digits belong to the Detail Viewer; everything else goes on to them. */
export function usePictureKeys(args: {
  engine: PeEngine | null;
  /** There are photos to work on. */
  open: boolean;
  busy: boolean;
  onExport: () => void;
  onCancel: () => void;
  onDeselect: () => boolean;
}) {
  const latest = React.useRef(args);
  React.useEffect(() => {
    latest.current = args;
  });

  React.useEffect(() => {
    const zoom = (factor: number) => {
      const { engine } = latest.current;
      const canvas = engine?.canvasElement;
      if (engine && canvas) {
        engine.zoomAt(canvas.clientWidth / 2, canvas.clientHeight / 2, factor);
      }
    };
    const hold = (held: boolean) => {
      const { engine } = latest.current;
      if (!engine || engine.panHeld === held) return;
      engine.panHeld = held;
      const host = engine.canvasElement?.parentElement;
      if (host) host.dataset.cursor = held ? "pan" : "";
    };

    const onKeyDown = (event: KeyboardEvent) => {
      const { open, busy } = latest.current;
      if (!open || event.defaultPrevented || shouldIgnoreGlobalShortcut(event)) return;
      if (document.querySelector('[aria-modal="true"]')) return;
      const target = event.target instanceof Element ? event.target : null;
      // Floating windows and old panels keep their own keys.
      if (target?.closest(".pt-window, .pw-legacy")) return;
      const picture = usePictureState.getState();
      const chord = (event.metaKey || event.ctrlKey) && !event.altKey;
      let handled = true;
      if (event.key === "Escape") {
        if (busy) latest.current.onCancel();
        else if (picture.group) picture.closeGroup();
        else if (!latest.current.onDeselect()) handled = false;
      } else if (chord && event.key.toLowerCase() === "e" && !event.shiftKey) {
        if (!busy) latest.current.onExport();
      } else if (chord && (event.key === "=" || event.key === "+")) zoom(1.25);
      else if (chord && event.key === "-") zoom(0.8);
      else if (chord && event.key === "0") latest.current.engine?.resetView();
      else if (chord || event.altKey) handled = false;
      else if (/^[1-5]$/.test(event.key)) {
        if (!busy) picture.setMode(MODES[Number(event.key) - 1].id);
      } else if (event.key === " " && !target?.closest("button, a, input, select, [role=option]")) {
        hold(true);
      } else handled = false;
      if (!handled) return;
      event.preventDefault();
      event.stopPropagation();
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === " ") hold(false);
    };
    const release = () => hold(false);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onKeyUp, true);
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onKeyUp, true);
      window.removeEventListener("blur", release);
    };
  }, []);
}
