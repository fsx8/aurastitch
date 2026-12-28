/** The photos of the panorama along the lower edge: choose, order, leave out,
 * remove, add. */

import React from "react";
import { useAppStore } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { useTr } from "../../../i18n";
import { pathBaseName } from "../../../lib/paths";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { CloseIcon, EyeIcon, EyeOffIcon, PlusIcon } from "../icons";
import { useViewState } from "../stage/viewState";
import { usePhotoThumb } from "./usePhotoThumb";

type Photo = ProjectStateResponse["project"]["images"][number];

const DRAG_START_PX = 5;

export function PhotoStrip(props: {
  photos: Photo[];
  /** Photos that found no place. */
  unplaced: ReadonlySet<number>;
  /** Only adding works while the photos are being lined up. */
  busy: boolean;
  commits: EditorCommits;
  onBeforeInclude: () => void;
  onAdd: () => void;
  onRemoveSelected: () => void;
}) {
  const tr = useTr();
  const { photos, commits, busy } = props;
  const selected = useAppStore((store) => store.selectedImageIds);
  const setSelected = useAppStore((store) => store.setSelectedImageIds);
  const listRef = React.useRef<HTMLDivElement | null>(null);
  const [focusId, setFocusId] = React.useState<number | null>(null);
  const [dropAt, setDropAt] = React.useState<number | null>(null);
  const dragged = React.useRef(false);

  const stop = photos.some((photo) => photo.id === focusId)
    ? focusId
    : (photos.find((photo) => selected.has(photo.id))?.id ?? photos[0]?.id ?? null);

  const focusPhoto = (id: number) => {
    setFocusId(id);
    listRef.current?.querySelector<HTMLElement>(`[data-photo="${id}"]`)?.focus();
  };
  const choose = (id: number, add: boolean) => {
    setFocusId(id);
    setSelected((before) => {
      if (!add) return before.size === 1 && before.has(id) ? new Set() : new Set([id]);
      const next = new Set(before);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  };
  const include = (photo: Photo) => {
    props.onBeforeInclude();
    void commits.run("project_set_images_enabled", {
      image_ids: [photo.id],
      enabled: !photo.enabled,
    });
  };
  /** Puts the photo before the one that is now at `to`. */
  const move = async (id: number, to: number) => {
    const order = photos.map((photo) => photo.id);
    const from = order.indexOf(id);
    const target = to > from ? to - 1 : to;
    if (from < 0 || target === from || target < 0 || target >= order.length) return;
    order.splice(target, 0, ...order.splice(from, 1));
    await commits.run("project_reorder_images", { new_order: order });
    window.requestAnimationFrame(() => {
      const moved = listRef.current?.querySelectorAll<HTMLElement>("[data-photo]")[target];
      if (moved) focusPhoto(Number(moved.dataset.photo));
    });
  };

  const onKeyDown = (event: React.KeyboardEvent, photo: Photo, index: number) => {
    if (event.metaKey || event.ctrlKey) return;
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    let handled = true;
    if (step !== 0 && event.altKey) {
      if (!busy) void move(photo.id, step > 0 ? index + 2 : index - 1);
    } else if (step !== 0 || event.key === "Home" || event.key === "End") {
      const to = event.key === "Home" ? 0 : event.key === "End" ? photos.length - 1 : index + step;
      const next = photos[to];
      if (next) {
        focusPhoto(next.id);
        setSelected(new Set([next.id]));
      }
    } else if (event.key === " ") choose(photo.id, event.shiftKey);
    else if (event.key === "Enter") {
      if (!busy) include(photo);
    } else if (event.key.toLowerCase() === "h") {
      if (!busy) useViewState.getState().toggleHidden(photo.image.path);
    } else if (event.key === "Delete" || event.key === "Backspace") {
      if (!busy) {
        if (!selected.has(photo.id)) setSelected(new Set([photo.id]));
        window.setTimeout(props.onRemoveSelected);
      }
    } else handled = false;
    if (!handled) return;
    event.preventDefault();
    event.stopPropagation();
  };

  /** Dragging a photo along the strip changes the order. */
  const onPointerDown = (event: React.PointerEvent<HTMLElement>, photo: Photo) => {
    dragged.current = false;
    if (event.button !== 0 || busy) return;
    const tile = event.currentTarget;
    const startX = event.clientX;
    let target: number | null = null;
    const place = (x: number): number => {
      const tiles = [...(listRef.current?.querySelectorAll<HTMLElement>("[data-photo]") ?? [])];
      const at = tiles.findIndex((other) => {
        // The place in the row; the dragged photo itself is under the pointer.
        const box = other.parentElement!.getBoundingClientRect();
        return x < box.left + box.width / 2;
      });
      return at < 0 ? tiles.length : at;
    };
    const onMove = (move: PointerEvent) => {
      if (!dragged.current) {
        if (Math.abs(move.clientX - startX) < DRAG_START_PX) return;
        dragged.current = true;
        tile.setPointerCapture(move.pointerId);
        tile.dataset.dragging = "";
      }
      tile.style.translate = `${move.clientX - startX}px`;
      const next = place(move.clientX);
      if (next !== target) {
        target = next;
        setDropAt(next);
      }
    };
    const onEnd = (end: PointerEvent) => {
      tile.removeEventListener("pointermove", onMove);
      tile.removeEventListener("pointerup", onEnd);
      tile.removeEventListener("pointercancel", onEnd);
      tile.style.translate = "";
      delete tile.dataset.dragging;
      setDropAt(null);
      if (dragged.current && target !== null && end.type === "pointerup") {
        void move(photo.id, target);
      }
    };
    tile.addEventListener("pointermove", onMove);
    tile.addEventListener("pointerup", onEnd);
    tile.addEventListener("pointercancel", onEnd);
  };

  return (
    <>
      <div
        ref={listRef}
        role="listbox"
        tabIndex={-1}
        aria-label={tr("Photos")}
        aria-multiselectable="true"
        aria-orientation="horizontal"
        className="pw-photos"
      >
        {photos.map((photo, index) => (
          <Thumb
            key={photo.image.path}
            photo={photo}
            number={index + 1}
            selected={selected.has(photo.id)}
            bad={props.unplaced.has(photo.id)}
            tabStop={photo.id === stop}
            dropBefore={dropAt === index}
            dropAfter={dropAt === photos.length && index === photos.length - 1}
            busy={busy}
            onKeyDown={(event) => onKeyDown(event, photo, index)}
            onPointerDown={(event) => onPointerDown(event, photo)}
            onClick={(event) => {
              if (!dragged.current)
                choose(photo.id, event.shiftKey || event.metaKey || event.ctrlKey);
            }}
            onInclude={() => include(photo)}
          />
        ))}
      </div>
      <button
        type="button"
        className="pw-add"
        aria-label={tr("Add photos")}
        title={tr("Add photos")}
        onClick={props.onAdd}
      >
        <PlusIcon />
      </button>
    </>
  );
}

function Thumb(props: {
  photo: Photo;
  number: number;
  selected: boolean;
  bad: boolean;
  tabStop: boolean;
  dropBefore: boolean;
  dropAfter: boolean;
  busy: boolean;
  onKeyDown: (event: React.KeyboardEvent) => void;
  onPointerDown: (event: React.PointerEvent<HTMLElement>) => void;
  onClick: (event: React.MouseEvent) => void;
  onInclude: () => void;
}) {
  const tr = useTr();
  const { photo } = props;
  const ref = React.useRef<HTMLDivElement | null>(null);
  const [seen, setSeen] = React.useState(false);
  React.useEffect(() => {
    const tile = ref.current;
    if (!tile || typeof IntersectionObserver === "undefined") {
      setSeen(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setSeen(true);
          observer.disconnect();
        }
      },
      { rootMargin: "0px 300px" },
    );
    observer.observe(tile);
    return () => observer.disconnect();
  }, []);
  const url = usePhotoThumb({ id: photo.id, path: photo.image.path }, seen);
  const name = pathBaseName(photo.image.path);
  const state = !photo.enabled
    ? tr("left out")
    : props.bad
      ? tr("not connected")
      : tr("in the panorama");
  const action = photo.enabled ? tr("Leave out") : tr("Use again");
  const hidden = useViewState((view) => view.hidden.has(photo.image.path));
  const look = hidden ? tr("Show again") : tr("Hide for now");
  return (
    <div
      className="pw-tile"
      data-drop={props.dropBefore ? "before" : props.dropAfter ? "after" : undefined}
    >
      <div
        ref={ref}
        role="option"
        aria-selected={props.selected}
        aria-label={tr("Photo {number}, {name}, {state}", { number: props.number, name, state })}
        aria-keyshortcuts="Enter H Delete Alt+ArrowLeft Alt+ArrowRight"
        tabIndex={props.tabStop ? 0 : -1}
        title={name}
        className="pw-thumb"
        data-photo={photo.id}
        data-off={photo.enabled ? undefined : ""}
        data-bad={props.bad ? "" : undefined}
        data-hidden={hidden ? "" : undefined}
        onKeyDown={props.onKeyDown}
        onPointerDown={props.onPointerDown}
        onClick={props.onClick}
      >
        {url ? <img src={url} alt="" draggable={false} /> : null}
        <span className="pw-badge" aria-hidden="true">
          {props.number}
        </span>
      </div>
      {props.busy ? null : (
        <button
          type="button"
          tabIndex={-1}
          className="pw-leave"
          aria-label={tr("{action}: photo {number}", { action, number: props.number })}
          title={action}
          onClick={props.onInclude}
        >
          {photo.enabled ? <CloseIcon size={12} /> : <PlusIcon size={12} />}
        </button>
      )}
      {props.busy || !photo.enabled ? null : (
        <button
          type="button"
          tabIndex={-1}
          className="pw-leave pw-look"
          data-hidden={hidden ? "" : undefined}
          aria-label={tr("{action}: photo {number}", { action: look, number: props.number })}
          title={tr("{action} (only here, not in the export)", { action: look })}
          onClick={() => useViewState.getState().toggleHidden(photo.image.path)}
        >
          {hidden ? <EyeOffIcon size={12} /> : <EyeIcon size={12} />}
        </button>
      )}
    </div>
  );
}
