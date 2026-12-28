/** What to do about photos that alignment could not connect, or about an
 * alignment that failed as a whole. It stands at the top of the column. */

import React from "react";
import { backendErrorText } from "../../../app/jobTexts";
import type { ProjectStateResponse } from "../../../app/types";
import type { UnplacedReason } from "../../../app/types/project";
import { k, type TranslateFn, useTr } from "../../../i18n";
import { WarnIcon } from "../icons";
import { usePictureState } from "../pictureState";
import type { AlignmentStatus } from "./alignmentStatus";
import { cancelCloserSearch, type SearchOutcome, useCloserSearch } from "./closerSearch";

type Project = ProjectStateResponse["project"];
type Loose = AlignmentStatus["unplaced"][number];

export function ProblemCard(props: {
  project: Project;
  status: AlignmentStatus;
  failure: string | null;
  selected: ReadonlySet<number>;
  onSelect: (ids: number[]) => void;
  onAlign: () => void;
  onSearch: (id: number) => void;
  onLeaveOut: (ids: number[]) => void;
}) {
  const { status, failure, selected } = props;
  if (failure !== null && !status.current) return <Failure {...props} failure={failure} />;
  const loose = status.unplaced.find((photo) => selected.has(photo.id)) ?? status.unplaced[0];
  return loose && status.placed > 0 ? <LooseCard key={loose.id} {...props} loose={loose} /> : null;
}

function Card(props: { title: string; children: React.ReactNode }) {
  const id = React.useId();
  return (
    <section className="pw-problem" tabIndex={-1} aria-labelledby={id} data-problem="">
      <h2 id={id}>
        <i className="pw-tick" data-warn="">
          <WarnIcon />
        </i>
        {props.title}
      </h2>
      {props.children}
    </section>
  );
}

function Failure(props: { project: Project; failure: string; onAlign: () => void }) {
  const tr = useTr();
  const openPair = usePictureState((state) => state.openPair);
  const [first, second] = props.project.images.filter((photo) => photo.enabled || photo.unplaced);
  return (
    <Card title={tr("The photos could not be lined up")}>
      <p>
        {props.failure
          ? backendErrorText(props.failure, tr)
          : tr("Do neighbouring photos share enough of the scene?")}
      </p>
      <button type="button" className="pw-btn pw-primary" onClick={props.onAlign}>
        {tr("Try again")}
      </button>
      {first && second ? (
        <button type="button" className="pw-btn" onClick={() => openPair([first.id, second.id])}>
          {tr("Set matching points by hand")}
        </button>
      ) : null}
    </Card>
  );
}

function LooseCard(props: {
  project: Project;
  status: AlignmentStatus;
  loose: Loose;
  onSelect: (ids: number[]) => void;
  onAlign: () => void;
  onSearch: (id: number) => void;
  onLeaveOut: (ids: number[]) => void;
}) {
  const tr = useTr();
  const { project, status, loose } = props;
  const { number } = loose;
  const { path } = project.images[number - 1].image;
  const searching = useCloserSearch((state) => state.path);
  const outcome = useCloserSearch((state) => state.outcomes[path]);
  const openPair = usePictureState((state) => state.openPair);
  const here = searching === path;
  const own = ownPoints(project, loose.id);
  const byHand = own > 0 || outcome?.kind === "nothing";

  const numberOf = (file: string | null) =>
    project.images.findIndex((photo) => photo.image.path === file) + 1;
  const setPoints = () => {
    const best = outcome?.kind === "nothing" ? numberOf(outcome.bestPair) : 0;
    openPair([loose.id, best > 0 ? project.images[best - 1].id : neighbourOf(project, number - 1)]);
  };

  const search = here ? (
    <button
      type="button"
      className="pw-btn pw-searching"
      title={tr("Stop the search")}
      onClick={cancelCloserSearch}
    >
      <span className="pw-spin" aria-hidden="true" />
      <span role="status">{tr("Searching\u2026")}</span>
    </button>
  ) : (
    <button
      type="button"
      className={`pw-btn ${byHand ? "" : "pw-primary"}`}
      disabled={searching !== null}
      title={tr("Looks for twice as many details, evenly spread over the photo")}
      onClick={() => props.onSearch(loose.id)}
    >
      {tr("Search photo {number} more closely", { number })}
    </button>
  );
  const points = (
    <button
      type="button"
      className={`pw-btn ${byHand && own === 0 ? "pw-primary" : ""}`}
      onClick={setPoints}
    >
      {tr("Set matching points by hand")}
    </button>
  );

  return (
    <Card title={tr("Photo {number} does not connect", { number })}>
      {status.unplaced.length > 1 ? (
        <div className="pw-chips" role="group" aria-label={tr("Photos that do not connect")}>
          {status.unplaced.map((photo) => (
            <button
              key={photo.id}
              type="button"
              aria-pressed={photo.id === loose.id}
              aria-label={tr("Photo {number}", { number: photo.number })}
              onClick={() => props.onSelect([photo.id])}
            >
              {photo.number}
            </button>
          ))}
        </div>
      ) : null}
      <p role={outcome ? "status" : undefined}>
        {own > 0
          ? own === 1
            ? tr("It has 1 point set by hand. Three or more on each pair give a good result.")
            : tr("It has {count} points set by hand.", { count: own })
          : outcome
            ? outcomeText(outcome, numberOf, tr)
            : tr(REASONS[loose.reason])}{" "}
        {status.placed === 1
          ? null
          : tr("The other {count} photos are joined.", { count: status.placed })}
      </p>
      {own > 0 ? (
        <button type="button" className="pw-btn pw-primary" disabled={here} onClick={props.onAlign}>
          {tr("Line up with these points")}
        </button>
      ) : null}
      {byHand && !here ? (
        <>
          {points}
          {own > 0 ? null : search}
        </>
      ) : (
        <>
          {search}
          {points}
        </>
      )}
      <button
        type="button"
        className="pw-btn pw-quiet"
        disabled={here}
        onClick={() => props.onLeaveOut([loose.id])}
      >
        {tr("Leave photo {number} out", { number })}
      </button>
      {status.unplaced.length > 1 ? (
        <button
          type="button"
          className="pw-btn pw-quiet"
          disabled={searching !== null}
          onClick={() => props.onLeaveOut(status.unplaced.map((photo) => photo.id))}
        >
          {tr("Leave all {count} out", { count: status.unplaced.length })}
        </button>
      ) : null}
    </Card>
  );
}

const REASONS: Record<UnplacedReason, string> = {
  few_points: k("Too little in it matched its neighbours, as often with sky or water."),
  no_overlap: k("Nothing in it was found in another photo. Does it belong to this panorama?"),
  blurred: k("It is too blurred to find details in it."),
};

function outcomeText(
  outcome: SearchOutcome,
  numberOf: (file: string | null) => number,
  tr: TranslateFn,
): string {
  if (outcome.kind === "failed") {
    return outcome.message
      ? backendErrorText(outcome.message, tr)
      : tr("The search stopped with an error.");
  }
  const number = numberOf(outcome.bestPair);
  if (outcome.points === 0 || number === 0) {
    return tr("The closer search found no match either.");
  }
  return outcome.points === 1
    ? tr("The closer search found only 1 match, with photo {number}.", { number })
    : tr("The closer search found only {count} matches, with photo {number}.", {
        count: outcome.points,
        number,
      });
}

/** Points of a photo that a person set; those of the matching are "auto_…". */
export function ownPoints(project: Project, id: number): number {
  const points = project.control_points?.points ?? [];
  return points.filter(
    (point) =>
      point.enabled !== false &&
      !point.id?.startsWith("auto_") &&
      (("image_i" in point && point.image_i === id) ||
        ("image_j" in point && point.image_j === id)),
  ).length;
}

/** The nearest photo in the order that has a place. */
function neighbourOf(project: Project, index: number): number {
  const others = project.images
    .map((photo, at) => ({ photo, far: Math.abs(at - index) }))
    .filter(({ photo, far }) => far > 0 && photo.enabled)
    .sort((a, b) => a.far - b.far);
  return others[0]?.photo.id ?? project.images[index === 0 ? 1 : 0].id;
}
