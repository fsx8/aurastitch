/** The column of the Points mode: how the photos connect, worst first, or the
 * points of the two photos that are open. */

import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { useDialogs } from "../../../components/dialogs/useDialogs";
import { useI18n, useTr } from "../../../i18n";
import { ChevronIcon } from "../icons";
import type { AlignmentStatus } from "../status/alignmentStatus";
import { PairColumn } from "./PairColumn";
import { hasLinkedPoints, KEEP_IN_PAIR, pairKey, type PointList } from "./pointList";
import { likelyPartner, usePointsState } from "./pointsState";
import type { PointActions } from "./usePointActions";
import { pixelLimit, pixels } from "./words";
import "./points.css";

/** More rows only on request; large sets have hundreds of pairs. */
const ROWS = 40;

type ColumnProps = {
  projectState: ProjectStateResponse;
  status: AlignmentStatus;
  list: PointList;
  actions: PointActions;
  selected: ReadonlySet<number>;
};

export function PointsColumn(props: ColumnProps & { pair: [number, number] | null }) {
  const { projectState, status, list, actions, pair } = props;
  if (!pair) return <Overview {...props} />;
  return (
    <PairColumn
      key={pairKey(...pair)}
      projectState={projectState}
      status={status}
      list={list}
      actions={actions}
      pair={pair}
    />
  );
}

function Overview({ projectState, status, list, actions, selected }: ColumnProps) {
  const tr = useTr();
  const { locale } = useI18n();
  const dialogs = useDialogs();
  const [every, setEvery] = React.useState(false);
  const [note, setNote] = React.useState("");
  const [finding, setFinding] = React.useState(false);
  const { project } = projectState;
  const { images } = project;
  const numbers = new Map(images.map((image, index) => [image.id, index + 1]));
  const { pairs, bad, points } = list;
  const rows = every ? pairs : pairs.slice(0, ROWS);
  const poor = pairs.some((pair) => pair.poor);
  const { openPair, set } = usePointsState.getState();

  if (hasLinkedPoints(project.control_points)) {
    return (
      <section className="pw-sec">
        <h2 tabIndex={-1}>{tr("How the photos connect")}</h2>
        <p>
          {tr("The points of this project link more than two photos. They cannot be changed here.")}
        </p>
      </section>
    );
  }

  const lookAtTwo = () => {
    const [first = images[0]?.id, second] = [...selected];
    if (first === undefined) return;
    const other = selected.size === 2 ? second : likelyPartner(project, first);
    if (other !== null) openPair(first, other);
  };
  const cleanUp = async () => {
    const values = await dialogs.form({
      title: tr("Remove points between distant photos"),
      description: tr(
        "Points between photos that are far apart are often mistakes. Leave a field empty to ignore it.",
      ),
      fields: [
        {
          id: "strip",
          label: tr("Photos in between, at most"),
          type: "number",
          min: 0,
          step: 1,
          placeholder: tr("no limit"),
        },
        {
          id: "links",
          label: tr("Other links between them, at most"),
          type: "number",
          min: 1,
          step: 1,
          placeholder: tr("no limit"),
        },
      ],
      validate: (now) =>
        now.strip.trim() === "" && now.links.trim() === ""
          ? { formError: tr("Fill in at least one field.") }
          : null,
      confirmText: tr("Remove"),
      cancelText: tr("Cancel"),
    });
    if (!values) return;
    const whole = (text: string) => (text.trim() === "" ? null : Math.floor(Number(text)));
    const between = whole(values.strip);
    const removed = await actions.cleanUp(
      between === null ? null : between + 1,
      whole(values.links),
    );
    if (removed !== null) {
      setNote(removed ? tr("{count} points removed", { count: removed }) : tr("Nothing to remove"));
    }
  };
  const find = async () => {
    setFinding(true);
    const found = await actions.find([]);
    setFinding(false);
    if (found !== null) setNote(foundText(tr, found));
  };

  return (
    <>
      <section className="pw-sec">
        <h2 tabIndex={-1} data-home="">
          {tr("How the photos connect")}
        </h2>
        {points.length === 0 ? (
          <p>
            {tr(
              "There are no matching points yet. Lining up the photos finds them, or you set them yourself.",
            )}
          </p>
        ) : bad.length > 0 ? (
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
              {tr("They pull the photos apart.")}
            </p>
            <button
              type="button"
              // The card above has the main step while a photo does not connect.
              className={status.unplaced.length > 0 ? "pw-btn" : "pw-btn pw-primary"}
              onClick={() => void actions.removeAndAlign(bad)}
            >
              {tr("Remove {count} and align again", { count: bad.length })}
            </button>
          </>
        ) : list.error !== null ? (
          <p>
            {pairs.some((pair) => pair.points.some((point) => (point.error ?? 0) > list.limit))
              ? tr("Some points are far off, but a pair keeps at least {count}.", {
                  count: KEEP_IN_PAIR,
                })
              : tr("No point stands out.")}
          </p>
        ) : null}
        {status.included > 1 && !status.current ? (
          <button
            type="button"
            className={bad.length > 0 ? "pw-btn" : "pw-btn pw-primary"}
            onClick={() => void actions.align()}
          >
            {status.stale ? tr("Align again") : tr("Line up")}
          </button>
        ) : null}
      </section>
      {pairs.length > 0 ? (
        <section className="pw-sec">
          <p>
            {poor
              ? tr("Thicker lines have more matching points. Yellow lines fit least well.")
              : tr("Thicker lines have more matching points.")}
          </p>
          <ul className="pw-rows pw-pairs" aria-label={tr("Connected photos")}>
            {rows.map((pair) => (
              <li key={pair.key}>
                <button
                  type="button"
                  data-pair={pair.key}
                  onClick={() => openPair(...pair.photos)}
                  onPointerEnter={() => usePointsState.setState({ hoverPair: pair.key })}
                  onPointerLeave={() => usePointsState.setState({ hoverPair: null })}
                  onFocus={() => usePointsState.setState({ hoverPair: pair.key })}
                  onBlur={() => usePointsState.setState({ hoverPair: null })}
                >
                  <b>{pair.photos.map((id) => numbers.get(id) ?? "?").join(" \u2013 ")}</b>
                  <span>
                    {pair.points.length === 1
                      ? tr("1 point")
                      : tr("{count} points", { count: pair.points.length })}
                  </span>
                  <em data-poor={pair.poor ? "" : undefined}>
                    {pair.error === null ? "" : `${pixels(pair.error, locale)} px`}
                  </em>
                  <ChevronIcon />
                </button>
              </li>
            ))}
          </ul>
          {rows.length < pairs.length ? (
            <button type="button" className="pw-link" onClick={() => setEvery(true)}>
              {tr("Show all {count} pairs", { count: pairs.length })}
            </button>
          ) : null}
        </section>
      ) : null}
      <section className="pw-sec pw-rows" aria-label={tr("More for points")}>
        <button type="button" data-pair="two" disabled={images.length < 2} onClick={lookAtTwo}>
          <span>{tr("Look at two photos")}</span>
          <ChevronIcon />
        </button>
        <button
          type="button"
          data-pair="table"
          disabled={points.length === 0}
          onClick={() => set({ table: true })}
        >
          <span>{tr("All points")}</span>
          <em>{points.length.toLocaleString(locale === "pseudo" ? "en" : locale)}</em>
          <ChevronIcon />
        </button>
        <button type="button" disabled={finding || status.included < 2} onClick={() => void find()}>
          <span>
            {finding
              ? tr("Looking for points\u2026")
              : points.length === 0
                ? tr("Find points")
                : tr("Find more points")}
          </span>
          {finding ? <i className="pw-spin" /> : null}
        </button>
        <button type="button" disabled={points.length === 0} onClick={() => void cleanUp()}>
          <span>{tr("Remove points between distant photos\u2026")}</span>
        </button>
        <button
          type="button"
          disabled={points.length === 0}
          onClick={() => void actions.removeAll()}
        >
          <span>{tr("Remove all points")}</span>
        </button>
        <p role="status" className="pw-note">
          {note}
        </p>
      </section>
    </>
  );
}

export function foundText(tr: ReturnType<typeof useTr>, found: number): string {
  if (found <= 0) return tr("No new points were found");
  return found === 1 ? tr("1 new point") : tr("{count} new points", { count: found });
}
