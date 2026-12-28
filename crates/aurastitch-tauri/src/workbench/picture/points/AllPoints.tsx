/** All points of the project in one table over the stage. Only the visible
 * rows exist, because large projects have tens of thousands of points. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { Segmented } from "../controls/Segmented";
import { CloseIcon } from "../icons";
import type { MatchPoint, PointList } from "./pointList";
import { usePointsState } from "./pointsState";
import type { PointActions } from "./usePointActions";
import { pixels } from "./words";

const ROW = 30;
const SPARE = 8;
type Column = "a" | "b" | "number" | "error";

export function AllPoints(props: {
  projectState: ProjectStateResponse;
  list: PointList;
  actions: PointActions;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { list, actions } = props;
  const { images } = props.projectState.project;
  const numbers = React.useMemo(
    () => new Map(images.map((image, index) => [image.id, index + 1])),
    [images],
  );
  const [order, setOrder] = React.useState<{ by: Column; down: boolean }>({
    by: "error",
    down: true,
  });
  const [show, setShow] = React.useState<"all" | "far">("all");
  const [marked, setMarked] = React.useState<ReadonlySet<string>>(new Set());
  const [at, setAt] = React.useState(0);
  const [from, setFrom] = React.useState(0);
  const [height, setHeight] = React.useState(400);
  const scroller = React.useRef<HTMLDivElement | null>(null);
  const closeRef = React.useRef<HTMLButtonElement | null>(null);
  React.useEffect(() => closeRef.current?.focus(), []);
  React.useEffect(() => {
    const box = scroller.current;
    if (!box || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => setHeight(box.clientHeight));
    observer.observe(box);
    return () => observer.disconnect();
  }, []);

  const rows = React.useMemo(() => {
    const value = (point: MatchPoint) =>
      order.by === "error"
        ? (point.error ?? -1)
        : order.by === "number"
          ? point.number
          : (numbers.get(point.photos[order.by === "a" ? 0 : 1]) ?? 0);
    const sign = order.down ? -1 : 1;
    return list.points
      .filter((point) => show === "all" || (point.error ?? 0) > list.limit)
      .sort((a, b) => sign * (value(a) - value(b)) || a.index - b.index);
  }, [list, numbers, order, show]);
  const doomed = rows.filter((point) => marked.has(point.key));
  const active = Math.min(at, Math.max(0, rows.length - 1));
  const first = Math.max(0, Math.min(from, rows.length - 1) - SPARE);
  const last = Math.min(rows.length, from + Math.ceil(height / ROW) + SPARE);

  const goTo = (index: number, extend: boolean) => {
    const next = Math.min(rows.length - 1, Math.max(0, index));
    if (!rows[next]) return;
    setAt(next);
    setMarked((before) =>
      extend ? new Set([...before, rows[active].key, rows[next].key]) : new Set([rows[next].key]),
    );
    const box = scroller.current;
    if (!box) return;
    // The head of the table covers the first row's height.
    const top = next * ROW;
    if (top < box.scrollTop) box.scrollTop = top;
    else if (top + 2 * ROW > box.scrollTop + box.clientHeight) {
      box.scrollTop = top + 2 * ROW - box.clientHeight;
    }
  };
  const open = (point: MatchPoint) =>
    usePointsState.getState().openPair(...point.photos, point.key);
  const remove = () => {
    if (doomed.length === 0) return;
    setMarked(new Set());
    void actions.remove(doomed);
  };

  const heads: Array<[Column, string]> = [
    ["a", tr("Photo")],
    ["b", tr("Other photo")],
    ["number", tr("Point")],
    ["error", tr("Off by")],
  ];
  return (
    <section className="pw-allpoints" aria-label={tr("All points")} data-testid="all-points">
      <header>
        <h2>{tr("All points")}</h2>
        <Segmented
          label={tr("Which points")}
          choices={[
            { value: "all", label: tr("All") },
            { value: "far", label: tr("Too far off") },
          ]}
          value={show}
          onChange={(next) => {
            setShow(next);
            setAt(0);
            setFrom(0);
            if (scroller.current) scroller.current.scrollTop = 0;
          }}
        />
        <span className="pw-grow" />
        <button type="button" className="pw-btn" disabled={doomed.length === 0} onClick={remove}>
          {doomed.length > 1 ? tr("Remove {count}", { count: doomed.length }) : tr("Remove")}
        </button>
        <button
          ref={closeRef}
          type="button"
          className="pw-icon"
          aria-label={tr("Close")}
          title={tr("Close")}
          onClick={() => usePointsState.getState().set({ table: false })}
        >
          <CloseIcon />
        </button>
      </header>
      <div
        ref={scroller}
        className="pw-tablescroll"
        role="grid"
        tabIndex={0}
        aria-label={tr("All points")}
        aria-rowcount={rows.length + 1}
        aria-multiselectable="true"
        aria-activedescendant={rows.length > 0 ? `point-row-${active}` : undefined}
        onScroll={(event) => {
          const next = Math.floor(event.currentTarget.scrollTop / ROW);
          // Rows come in groups, not one by one while it scrolls.
          if (Math.abs(next - from) >= SPARE / 2 || next === 0) setFrom(next);
        }}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return;
          const page = Math.max(1, Math.floor(height / ROW) - 2);
          const chord = event.metaKey || event.ctrlKey;
          const steps: Record<string, number> = {
            ArrowDown: active + 1,
            ArrowUp: active - 1,
            PageDown: active + page,
            PageUp: active - page,
            Home: 0,
            End: rows.length - 1,
          };
          if (chord && event.key.toLowerCase() === "a") {
            setMarked(new Set(rows.map((point) => point.key)));
          } else if (chord || event.altKey) return;
          else if (event.key in steps) goTo(steps[event.key], event.shiftKey);
          else if (event.key === "Enter") {
            if (rows[active]) open(rows[active]);
          } else if (event.key === "Delete" || event.key === "Backspace") remove();
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}
      >
        <div role="row" aria-rowindex={1} className="pw-tablehead">
          {heads.map(([id, label]) => (
            <span
              key={id}
              role="columnheader"
              aria-sort={order.by !== id ? "none" : order.down ? "descending" : "ascending"}
            >
              <button
                type="button"
                onClick={() =>
                  setOrder((now) => ({ by: id, down: now.by === id ? !now.down : id === "error" }))
                }
              >
                {label}
                {order.by === id ? (
                  <i aria-hidden="true">{order.down ? "\u2193" : "\u2191"}</i>
                ) : null}
              </button>
            </span>
          ))}
        </div>
        <TableBody count={rows.length} first={first}>
          {rows.slice(first, last).map((point, offset) => {
            const index = first + offset;
            return (
              // The grid takes the keys; the row only the pointer.
              <div
                key={point.key}
                id={`point-row-${index}`}
                role="row"
                tabIndex={-1}
                aria-rowindex={index + 2}
                aria-selected={marked.has(point.key)}
                data-active={index === active ? "" : undefined}
                onMouseDown={(event) => {
                  event.preventDefault();
                  scroller.current?.focus({ preventScroll: true });
                  setAt(index);
                  if (event.shiftKey) {
                    const [low, high] = [Math.min(active, index), Math.max(active, index)];
                    setMarked(new Set(rows.slice(low, high + 1).map((entry) => entry.key)));
                  } else if (event.metaKey || event.ctrlKey) {
                    const next = new Set(marked);
                    if (!next.delete(point.key)) next.add(point.key);
                    setMarked(next);
                  } else setMarked(new Set([point.key]));
                }}
                onDoubleClick={() => open(point)}
              >
                <span role="gridcell">{numbers.get(point.photos[0]) ?? "?"}</span>
                <span role="gridcell">{numbers.get(point.photos[1]) ?? "?"}</span>
                <span role="gridcell">{point.number}</span>
                <span role="gridcell" data-poor={(point.error ?? 0) > list.limit ? "" : undefined}>
                  {point.error === null ? "\u2013" : `${pixels(point.error, locale)} px`}
                </span>
              </div>
            );
          })}
        </TableBody>
      </div>
      <footer>
        {tr("Double-click or Enter shows a point in its two photos. Delete removes it.")}
      </footer>
    </section>
  );
}

function TableBody(props: { count: number; first: number; children: React.ReactNode }) {
  const body = React.useRef<HTMLDivElement | null>(null);
  React.useLayoutEffect(() => {
    body.current?.style.setProperty("--rows", String(props.count));
    body.current?.style.setProperty("--first", String(props.first));
  }, [props.count, props.first]);
  return (
    <div ref={body} role="rowgroup" className="pw-tablebody">
      <div role="presentation">{props.children}</div>
    </div>
  );
}
