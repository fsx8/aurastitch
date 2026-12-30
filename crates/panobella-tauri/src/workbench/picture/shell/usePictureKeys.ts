import React from "react";
import { shouldIgnoreGlobalShortcut } from "../../../shortcuts/keys";
import { usePictureState } from "../pictureState";
import { MODES } from "../registry";
import type { StageView } from "../stage/stageView";

/** Keys of the Picture window. They run before the commands of the app, whose
 * digits belong to the Detail Viewer; everything else goes on to them. */
export function usePictureKeys(args: {
  /** What the keys zoom and move. */
  view: StageView | null;
  /** There are photos to work on. */
  open: boolean;
  busy: boolean;
  onExport: () => void;
  onCancel: () => void;
  /** Puts a tool away; true when there was one. */
  onStepBack: () => boolean;
  onDeselect: () => boolean;
  /** Removes the selected photos; false when there are none to remove. */
  onRemove: () => boolean;
}) {
  const latest = React.useRef(args);
  React.useEffect(() => {
    latest.current = args;
  });

  React.useEffect(() => {
    const zoom = (factor: number) => {
      const { view } = latest.current;
      const canvas = view?.canvasElement;
      if (view && canvas) {
        view.zoomAt(canvas.clientWidth / 2, canvas.clientHeight / 2, factor);
      }
    };
    const hold = (held: boolean) => {
      const { view } = latest.current;
      if (!view || view.panHeld === held) return;
      view.panHeld = held;
      const host = view.canvasElement?.parentElement;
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
        else if (latest.current.onStepBack()) handled = true;
        else if (picture.group) picture.closeGroup();
        else if (picture.allPhotos) picture.setAllPhotos(false);
        else if (!latest.current.onDeselect()) handled = false;
      } else if (chord && event.key.toLowerCase() === "e" && !event.shiftKey) {
        if (!busy) latest.current.onExport();
      } else if (chord && (event.key === "=" || event.key === "+")) zoom(1.25);
      else if (chord && event.key === "-") zoom(0.8);
      else if (chord && event.key === "0") latest.current.view?.resetView();
      else if (chord || event.altKey) handled = false;
      else if (/^[1-9]$/.test(event.key)) {
        const entry = MODES[Number(event.key) - 1];
        if (entry && !busy) picture.setMode(entry.id);
        else handled = false;
      } else if (event.key === "Delete" || event.key === "Backspace") {
        // The strip removes the photo that has the focus.
        const inStrip = target?.closest(".pw-strip");
        handled = !inStrip && !busy && latest.current.onRemove();
      } else if (
        event.key === " " &&
        // The cursor of a mode has the focus after every click, too.
        (!target?.closest("button, a, input, select, [role=option]") ||
          target.matches('[data-by="pointer"] :is(.pw-ring, .pw-paircursor)'))
      ) {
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
