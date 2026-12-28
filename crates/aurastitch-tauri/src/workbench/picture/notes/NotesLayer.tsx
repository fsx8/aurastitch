/** Notes over the panorama. A click sets a pin, a drag a box; the text comes
 * after. Everything follows the picture outside React. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine } from "../../renderer/PeEngine";
import { placeInOutput } from "../groups/colour/PickLayer";
import { KeyboardCursor } from "../stage/keyboardCursor";
import type { StageIdle } from "../stage/StageIdle";
import { useLastInput } from "../stage/useLastInput";
import { useViewState } from "../stage/viewState";
import { type Note, notesOf, type Place, withNote, withoutNote } from "./notes";
import "./notes.css";

/** A pointer that moves less than this clicks. */
const CLICK_PX = 5;

export function NotesLayer(props: {
  projectState: ProjectStateResponse;
  engine: PeEngine;
  idle: StageIdle;
  commits: EditorCommits;
}) {
  const tr = useTr();
  const { engine, idle, commits } = props;
  const doc = props.projectState.project.editor_ui.annotations;
  const notes = React.useMemo(() => notesOf(doc), [doc]);
  const [open, setOpen] = React.useState<Note | null>(null);
  const [text, setText] = React.useState("");
  const rootRef = React.useRef<HTMLDivElement | null>(null);
  const ringRef = React.useRef<HTMLButtonElement | null>(null);
  const boxRef = React.useRef<HTMLDivElement | null>(null);
  const cursor = React.useRef<KeyboardCursor | null>(null);
  const drag = React.useRef<{ from: [number, number]; at: [number, number] } | null>(null);
  useLastInput(rootRef);

  const place = React.useCallback(() => {
    const affine = engine.baseCanvasAffine();
    if (!affine) return;
    const [a, , , d, e, f] = affine;
    const crop = engine.cropOrCanvas;
    rootRef.current?.querySelectorAll<HTMLElement>("[data-place]").forEach((element) => {
      const [u, v, w, h] = element.dataset.place!.split(" ").map(Number);
      element.style.setProperty("--x", `${a * (crop.x + u * crop.width) + e}px`);
      element.style.setProperty("--y", `${d * (crop.y + v * crop.height) + f}px`);
      element.style.setProperty("--w", `${a * (w || 0) * crop.width}px`);
      element.style.setProperty("--h", `${d * (h || 0) * crop.height}px`);
    });
  }, [engine]);
  React.useEffect(() => idle.follow(place), [idle, place]);
  React.useLayoutEffect(place);

  const edit = (note: Note) => {
    setText(note.text);
    setOpen(note);
  };
  const create = (where: Place) =>
    edit({ id: crypto.randomUUID(), text: "", place: where, locked: false });
  const close = () => {
    setOpen(null);
    ringRef.current?.focus();
  };
  const save = async () => {
    if (!open) return;
    const annotations = withNote(doc, open.id, open.place, text);
    if (await commits.run("project_set_annotations", { annotations })) close();
  };
  const remove = async () => {
    if (!open) return;
    const annotations = withoutNote(doc, open.id);
    if (await commits.run("project_set_annotations", { annotations })) close();
  };

  const finish = (from: [number, number], to: [number, number]) => {
    const start = placeInOutput(engine, ...from);
    if (!start) return;
    const end = placeInOutput(engine, ...to);
    if (Math.hypot(to[0] - from[0], to[1] - from[1]) < CLICK_PX || !end) {
      create({ at: start });
      return;
    }
    create({
      box: {
        x: Math.min(start[0], end[0]),
        y: Math.min(start[1], end[1]),
        width: Math.abs(end[0] - start[0]),
        height: Math.abs(end[1] - start[1]),
      },
    });
  };
  const latest = React.useRef(finish);
  React.useEffect(() => {
    latest.current = finish;
  });

  React.useEffect(() => {
    const canvas = engine.canvasElement;
    const put = (x: number, y: number) => {
      ringRef.current?.style.setProperty("--x", `${x}px`);
      ringRef.current?.style.setProperty("--y", `${y}px`);
    };
    let from: [number, number] | null = null;
    let to: [number, number] = [0, 0];
    const keys = new KeyboardCursor({
      size: () => ({ width: canvas?.clientWidth ?? 0, height: canvas?.clientHeight ?? 0 }),
      moved: put,
      click: (x, y) => latest.current([x, y], [x, y]),
      begin: (x, y) => {
        from = [x, y];
        to = [x, y];
      },
      extend: (x, y) => {
        to = [x, y];
        if (from) drawBox(boxRef.current, from, to);
      },
      end: () => {
        if (!from) return;
        drawBox(boxRef.current, from, from);
        latest.current(from, to);
        from = null;
      },
    });
    cursor.current = keys;
    put(...keys.position);
    ringRef.current?.focus();
    return () => {
      keys.stop();
      cursor.current = null;
    };
  }, [engine]);

  // Escape closes the text first, then the notes.
  React.useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || document.querySelector('[aria-modal="true"]')) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (open) {
        setOpen(null);
        ringRef.current?.focus();
      } else useViewState.setState({ notes: false });
    };
    window.addEventListener("keydown", escape, true);
    return () => window.removeEventListener("keydown", escape, true);
  }, [open]);

  const shown = open && !notes.some((note) => note.id === open.id) ? [...notes, open] : notes;
  const at = (event: React.PointerEvent<HTMLElement>): [number, number] => {
    const box = rootRef.current!.getBoundingClientRect();
    return [event.clientX - box.left, event.clientY - box.top];
  };

  return (
    <div
      ref={rootRef}
      className="pw-notes"
      data-testid="notes-layer"
      role="presentation"
      onPointerDown={(event) => {
        if (event.button !== 0 || engine.panHeld) return;
        event.stopPropagation();
        if (event.target !== event.currentTarget) return;
        const here = at(event);
        drag.current = { from: here, at: here };
        event.currentTarget.setPointerCapture(event.pointerId);
      }}
      onPointerMove={(event) => {
        const line = drag.current;
        if (!line) return;
        line.at = at(event);
        drawBox(boxRef.current, line.from, line.at);
      }}
      onPointerUp={(event) => {
        const line = drag.current;
        drag.current = null;
        if (!line) return;
        drawBox(boxRef.current, line.from, line.from);
        event.stopPropagation();
        cursor.current?.put(...line.at);
        finish(line.from, line.at);
      }}
    >
      <button
        ref={ringRef}
        type="button"
        className="pw-ring"
        aria-label={tr("Place for a note")}
        title={tr("The arrow keys move it, Enter sets a note. Hold Space to draw a box.")}
        onKeyDown={(event) => {
          if (rootRef.current?.dataset.by === "pointer" && event.key === " ") return;
          if (!cursor.current?.keyDown(event)) return;
          event.preventDefault();
          event.stopPropagation();
        }}
        onKeyUp={(event) => cursor.current?.keyUp(event.key)}
        onBlur={() => cursor.current?.stop()}
      />
      <div ref={boxRef} className="pw-newbox" hidden />
      {shown.map((note, index) => {
        const { place: where } = note;
        const box = "box" in where ? where.box : null;
        return (
          <button
            key={note.id}
            type="button"
            className={box ? "pw-notebox" : "pw-pin"}
            data-place={
              "box" in where
                ? [where.box.x, where.box.y, where.box.width, where.box.height].join(" ")
                : where.at.join(" ")
            }
            data-open={open?.id === note.id ? "" : undefined}
            disabled={note.locked}
            aria-label={tr("Note {number}: {text}", {
              number: index + 1,
              text: note.text || tr("without text"),
            })}
            onClick={() => edit(note)}
          >
            {note.text ? <span>{note.text}</span> : null}
          </button>
        );
      })}
      <div className="pw-notebar">
        <span>{tr("Click for a note, drag for a box")}</span>
        <button
          type="button"
          className="pw-btn"
          onClick={() => useViewState.setState({ notes: false })}
        >
          {tr("Done")}
        </button>
      </div>
      {open ? (
        <form
          className="pw-notetext"
          data-place={("box" in open.place
            ? [open.place.box.x, open.place.box.y]
            : open.place.at
          ).join(" ")}
          onSubmit={(event) => {
            event.preventDefault();
            void save();
          }}
        >
          <textarea
            key={open.id}
            ref={focusOnce}
            rows={3}
            value={text}
            aria-label={tr("Text of the note")}
            placeholder={tr("Text, or leave it empty")}
            onChange={(event) => setText(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
              event.preventDefault();
              void save();
            }}
          />
          <footer>
            {notes.some((note) => note.id === open.id) ? (
              <button type="button" className="pw-btn pw-quiet" onClick={() => void remove()}>
                {tr("Delete")}
              </button>
            ) : null}
            <span className="pw-grow" />
            <button type="button" className="pw-btn" onClick={close}>
              {tr("Cancel")}
            </button>
            <button type="submit" className="pw-btn pw-primary">
              {tr("Save")}
            </button>
          </footer>
        </form>
      ) : null}
    </div>
  );
}

/** The box that is being drawn; none while it is as small as a click. */
function drawBox(frame: HTMLElement | null, from: [number, number], to: [number, number]): void {
  if (!frame) return;
  frame.style.setProperty("--x", `${Math.min(from[0], to[0])}px`);
  frame.style.setProperty("--y", `${Math.min(from[1], to[1])}px`);
  frame.style.setProperty("--w", `${Math.abs(to[0] - from[0])}px`);
  frame.style.setProperty("--h", `${Math.abs(to[1] - from[1])}px`);
  frame.hidden = Math.hypot(to[0] - from[0], to[1] - from[1]) < CLICK_PX;
}

function focusOnce(element: HTMLTextAreaElement | null): void {
  element?.focus();
}
