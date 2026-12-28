/** The column beside two open photos: what is wrong with their points, how
 * they are shown, and the list of them. */

import React from "react";
import { setCpEditorPreferences, useCpEditorPreferences } from "../../../app/cpEditorPreferences";
import type { ProjectStateResponse } from "../../../app/types";
import { useI18n, useTr } from "../../../i18n";
import { LiveSlider } from "../controls/LiveSlider";
import { BackIcon, CloseIcon } from "../icons";
import type { AlignmentStatus } from "../status/alignmentStatus";
import { type MatchPoint, pairKey, type PointList } from "./pointList";
import { foundText } from "./PointsColumn";
import { usePointsState } from "./pointsState";
import type { PointActions } from "./usePointActions";
import { pixelLimit, pixels } from "./words";

export function PairColumn(props: {
  projectState: ProjectStateResponse;
  status: AlignmentStatus;
  list: PointList;
  actions: PointActions;
  pair: [number, number];
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { list, actions, pair, status } = props;
  const { images } = props.projectState.project;
  const [a, b] = pair.map((id) => images.findIndex((image) => image.id === id) + 1);
  const found = list.pairs.find((entry) => entry.key === pairKey(...pair));
  const points = found?.points ?? [];
  const bad = found?.bad ?? [];
  const prefs = useCpEditorPreferences();
  const brightness = usePointsState((state) => state.brightness);
  const [note, setNote] = React.useState("");
  const [finding, setFinding] = React.useState(false);
  const listId = React.useId();
  const find = async () => {
    setFinding(true);
    const more = await actions.find([pair]);
    setFinding(false);
    if (more !== null) setNote(foundText(tr, more));
  };
  const aid = (key: "link_scrollbars" | "auto_add" | "auto_contrast", label: string) => (
    <label className="pw-tickbox">
      <input
        type="checkbox"
        checked={prefs[key]}
        onChange={(event) => setCpEditorPreferences({ [key]: event.currentTarget.checked })}
      />
      <span>{label}</span>
    </label>
  );

  return (
    <>
      <div className="pw-pairhead">
        <button
          type="button"
          className="pw-icon"
          data-home=""
          aria-label={tr("Back")}
          title={tr("Back")}
          onClick={() => usePointsState.setState({ pair: null, point: null, half: false })}
        >
          <BackIcon />
        </button>
        <h2>{tr("Photos {a} and {b}", { a, b })}</h2>
      </div>
      <section className="pw-sec">
        {bad.length > 0 ? (
          <>
            <p className="pw-finding">
              <strong>
                {bad.length === 1
                  ? tr("1 of {total} points is more than {limit} px off.", {
                      total: points.length,
                      limit: pixelLimit(list.limit, locale),
                    })
                  : tr("{count} of {total} points are more than {limit} px off.", {
                      count: bad.length,
                      total: points.length,
                      limit: pixelLimit(list.limit, locale),
                    })}
              </strong>{" "}
              {tr("They pull the two photos apart.")}
            </p>
            <button
              type="button"
              className="pw-btn pw-primary"
              onClick={() => void actions.removeAndAlign(bad)}
            >
              {tr("Remove {count} and align again", { count: bad.length })}
            </button>
          </>
        ) : !status.current && status.included > 1 ? (
          <button type="button" className="pw-btn pw-primary" onClick={() => void actions.align()}>
            {status.stale ? tr("Align again") : tr("Line up")}
          </button>
        ) : null}
        <p>{tr("Click the same detail in both photos to add a point. Drag a point to move it.")}</p>
      </section>
      <section className="pw-sec">
        <details className="pw-more">
          <summary>{tr("Options")}</summary>
          {aid("link_scrollbars", tr("Move both photos together"))}
          {aid("auto_add", tr("Find the same detail in the other photo"))}
          {aid("auto_contrast", tr("More contrast"))}
          <LiveSlider
            label={tr("Brightness on screen")}
            unit=""
            value={brightness}
            min={-2}
            max={3}
            step={0.1}
            onLive={(next) => usePointsState.getState().set({ brightness: next })}
            onCommit={(next) => usePointsState.getState().set({ brightness: next })}
          />
        </details>
        <button type="button" className="pw-btn" disabled={finding} onClick={() => void find()}>
          {finding
            ? tr("Looking for points\u2026")
            : points.length === 0
              ? tr("Find points")
              : tr("Find more points")}
        </button>
        <p role="status" className="pw-note">
          {note}
        </p>
      </section>
      {points.length > 0 ? (
        <section className="pw-sec pw-pointlist">
          <h2 id={listId}>
            {tr("Points")}
            <small>{tr("Off by")}</small>
          </h2>
          <PointRows points={points} limit={list.limit} labelId={listId} actions={actions} />
        </section>
      ) : null}
    </>
  );
}

/** One stop in the tab order; the arrow keys go through the points and show
 * each, Delete removes it. */
function PointRows(props: {
  points: MatchPoint[];
  limit: number;
  labelId: string;
  actions: PointActions;
}) {
  const tr = useTr();
  const { locale } = useI18n();
  const { limit, actions } = props;
  const chosen = usePointsState((state) => state.point);
  const rows = React.useMemo(
    () =>
      [...props.points].sort((a, b) => (b.error ?? -1) - (a.error ?? -1) || a.number - b.number),
    [props.points],
  );
  const listRef = React.useRef<HTMLUListElement | null>(null);
  const at = Math.max(
    0,
    rows.findIndex((point) => point.key === chosen),
  );
  React.useEffect(() => {
    if (!chosen) return;
    // The row, not its button: WebKit does not scroll to what
    // `content-visibility` has not laid out yet. A new point also changes its
    // place once its distance is known.
    listRef.current?.children[at]?.scrollIntoView?.({ block: "nearest" });
  }, [chosen, at]);
  /** The row after a removed one takes the focus. */
  const refocus = React.useRef<string | null>(null);
  React.useLayoutEffect(() => {
    if (!refocus.current) return;
    const index = rows.findIndex((point) => point.key === refocus.current);
    refocus.current = null;
    listRef.current?.querySelectorAll<HTMLElement>("[data-row]")[Math.max(0, index)]?.focus();
  }, [rows]);
  const show = usePointsState.getState().showPoint;
  const remove = (point: MatchPoint, keepFocus: boolean) => {
    const index = rows.indexOf(point);
    const next = rows[index + 1] ?? rows[index - 1];
    if (keepFocus && next) refocus.current = next.key;
    usePointsState.getState().set({ point: keepFocus ? (next?.key ?? null) : null });
    void actions.remove([point]);
  };
  return (
    <ul ref={listRef} className="pw-pointrows" aria-labelledby={props.labelId}>
      {rows.map((point, index) => (
        <li key={point.key} data-chosen={point.key === chosen ? "" : undefined}>
          <button
            type="button"
            data-row=""
            tabIndex={index === at ? 0 : -1}
            aria-current={point.key === chosen ? "true" : undefined}
            onClick={() => show(point.key)}
            onPointerEnter={() => usePointsState.setState({ hoverPoint: point.key })}
            onPointerLeave={() => usePointsState.setState({ hoverPoint: null })}
            onKeyDown={(event) => {
              if (event.metaKey || event.ctrlKey || event.altKey) return;
              if (event.key === "Delete" || event.key === "Backspace") {
                event.preventDefault();
                event.stopPropagation();
                remove(point, true);
                return;
              }
              const to =
                event.key === "ArrowDown"
                  ? index + 1
                  : event.key === "ArrowUp"
                    ? index - 1
                    : event.key === "Home"
                      ? 0
                      : event.key === "End"
                        ? rows.length - 1
                        : null;
              if (to === null) return;
              event.preventDefault();
              if (!rows[to]) return;
              show(rows[to].key);
              listRef.current?.querySelectorAll<HTMLElement>("[data-row]")[to]?.focus();
            }}
          >
            <b>{point.number}</b>
            <em data-poor={(point.error ?? 0) > limit ? "" : undefined}>
              {point.error === null ? "\u2013" : `${pixels(point.error, locale)} px`}
            </em>
          </button>
          <button
            type="button"
            className="pw-icon"
            tabIndex={-1}
            aria-label={tr("Remove point {number}", { number: point.number })}
            title={tr("Remove point {number}", { number: point.number })}
            onClick={() => remove(point, false)}
          >
            <CloseIcon />
          </button>
        </li>
      ))}
    </ul>
  );
}
