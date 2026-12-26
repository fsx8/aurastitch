import React from "react";
import { cn } from "../../lib/ui";
import { DlgCloseIcon } from "../icons";
import {
  PT_WINDOW_MIN_HEIGHT,
  PT_WINDOW_MIN_WIDTH,
  type PtWindowFrame,
} from "../shell/windowsSlice";

/**
 * Floating frame inside the main window. Drag by the
 * title bar, resize from the bottom-right handle, click anywhere to raise
 * (z-order), close from the title-bar glyph. Geometry lives in the persisted
 * windows slice; this component only reports deltas.
 */
export type PtWindowProps = {
  id: string;
  title: string;
  frame: PtWindowFrame;
  /** Highest z among open windows — the frame renders on top when equal. */
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
  children: React.ReactNode;
};

export function PtWindow(props: PtWindowProps) {
  const { frame } = props;
  const dragRef = React.useRef<{
    kind: "move" | "resize";
    startX: number;
    startY: number;
    originX: number;
    originY: number;
    originW: number;
    originH: number;
  } | null>(null);

  const beginDrag = (kind: "move" | "resize") => (event: React.MouseEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    props.onFocus();
    dragRef.current = {
      kind,
      startX: event.clientX,
      startY: event.clientY,
      originX: frame.x,
      originY: frame.y,
      originW: frame.width,
      originH: frame.height,
    };
  };

  React.useEffect(() => {
    const onMove = (event: MouseEvent) => {
      const drag = dragRef.current;
      if (!drag) return;
      const dx = event.clientX - drag.startX;
      const dy = event.clientY - drag.startY;
      if (drag.kind === "move") {
        props.onMove(drag.originX + dx, drag.originY + dy);
      } else {
        props.onResize(
          Math.max(PT_WINDOW_MIN_WIDTH, drag.originW + dx),
          Math.max(PT_WINDOW_MIN_HEIGHT, drag.originH + dy),
        );
      }
    };
    const onUp = () => {
      dragRef.current = null;
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [props]);

  return (
    <div
      // Inline geometry is the only way to express arbitrary drag/resize
      // offsets; allowlisted in refactorGuardrails.test.ts (same rationale as
      // the virtual-table spacer exception).
      style={{
        left: frame.x,
        top: frame.y,
        width: frame.width,
        height: frame.height,
        zIndex: frame.z,
      }}
      role="dialog"
      aria-label={props.title}
      className="pt-window"
      onMouseDown={props.onFocus}
      data-pt-window={props.id}
    >
      <div
        className="pt-window-titlebar"
        onMouseDown={beginDrag("move")}
        data-testid={`pt-window-titlebar-${props.id}`}
      >
        <span className="pt-window-title">{props.title}</span>
        <button
          type="button"
          className="pt-collapse-btn"
          aria-label={`Close ${props.title}`}
          title={`Close ${props.title}`}
          onClick={props.onClose}
          onMouseDown={(event) => event.stopPropagation()}
        >
          <DlgCloseIcon size={12} />
        </button>
      </div>
      <div className={cn("pt-window-body")}>{props.children}</div>
      <div
        className="pt-window-resize-handle"
        role="separator"
        aria-label={`Resize ${props.title}`}
        onMouseDown={beginDrag("resize")}
        data-testid={`pt-window-resize-${props.id}`}
      />
    </div>
  );
}
