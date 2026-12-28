import { useAppStore } from "../../../app/store";
import { useTr } from "../../../i18n";
import type { RunState } from "../align/alignRun";
import { alignStep } from "./alignSteps";

/** The card on the stage while the photos are lined up. CSS shows it only
 * after a moment, so a quick run does not flash one. */
export function AlignProgress(props: { run: RunState; count: number }) {
  const tr = useTr();
  const job = useAppStore((store) => store.jobs.find((entry) => entry.id === props.run.jobId));
  const step = alignStep(job?.message);
  const label =
    props.run.phase === "waiting"
      ? tr("{count} photos added", { count: props.count })
      : props.run.phase === "settling"
        ? tr("Preparing the picture")
        : tr(step.label);
  const progress = props.run.phase === "settling" ? 1 : Math.min(1, job?.progress ?? 0);
  return (
    <div className="pw-progress">
      <div>
        <span className="pw-spin" aria-hidden="true" />
        <span role="status">
          {props.run.reason === "export" ? tr("Before the export: {step}", { step: label }) : label}
        </span>
        {step.done !== null && step.total !== null ? (
          <small>{tr("{done} of {total}", { done: step.done, total: step.total })}</small>
        ) : null}
      </div>
      <progress max={1} value={progress} aria-label={tr("Progress")} />
    </div>
  );
}
