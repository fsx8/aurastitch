import type { I18nVars } from "../../../i18n";
import React from "react";
import { Modal } from "../../../components/dialogs/Modal";
import { cn } from "../../../lib/ui";
import type {
  LensDbAutoMatchResponse,
  LensDbMatchCandidateV1,
} from "../../../app/types";

type LensDbReviewState = { resp: LensDbAutoMatchResponse; selected_idx: number } | null;

export function LensDbReviewModal(props: {
  review: LensDbReviewState;
  selectedLensGroupId: string | null;
  tr: (key: string, vars?: I18nVars) => string;
  onClose: () => void;
  onSelectCandidate: (index: number) => void;
  onPersistNoMatch: () => void;
  onApplyMatch: () => void;
}) {
  const d = props.review;
  const outcome = d?.resp.outcome;
  const canPersist = !!outcome && outcome.status !== "matched";
  const canApply = !!outcome && outcome.status !== "no_match";

  function candidateRow(
    review: NonNullable<LensDbReviewState>,
    candidate: LensDbMatchCandidateV1,
    index: number,
    selectable: boolean
  ) {
    const selected = selectable && review.selected_idx === index;
    return (
      <label
        key={`${candidate.entry_stable_id}/${candidate.variant_stable_id}/${index}`}
        className={cn(
          "block rounded-box border p-2.5",
          selected
            ? "cursor-pointer border-primary/30 bg-primary/10"
            : selectable
              ? "cursor-pointer border-base-300 bg-base-100"
              : "border-base-300 bg-base-100"
        )}
      >
        <div className="flex flex-wrap items-center gap-2.5">
          {selectable ? (
            <input
              type="radio"
              name="lensdb-candidate"
              checked={selected}
              onChange={() => props.onSelectCandidate(index)}
            />
          ) : null}
          <div className="font-mono text-xs font-extrabold">
            {candidate.entry_stable_id}/{candidate.variant_stable_id}
          </div>
          <div className="text-xs text-base-content/60">
            score {candidate.score.total_score.toFixed(3)}
          </div>
        </div>
        <div className="mt-2 grid gap-2 text-[11px] text-base-content/70 md:grid-cols-2">
          <div>
            Camera: {candidate.query.camera_make ?? ""} {candidate.query.camera_model ?? ""}
            <div className="text-base-content/55">
              camera_score {candidate.score.camera_score.toFixed(3)}
            </div>
          </div>
          <div>
            Lens: {candidate.query.lens_model ?? ""}
            <div className="text-base-content/55">
              lens_score {candidate.score.lens_score.toFixed(3)}
            </div>
          </div>
          <div>
            Focal: {candidate.query.focal_length_mm ?? ""}
            <div className="text-base-content/55">
              focal_score {candidate.score.focal_length_score.toFixed(3)}
            </div>
          </div>
          <div>
            Orientation: {candidate.query.orientation ?? ""}
            <div className="text-base-content/55">
              orientation_score {candidate.score.orientation_score.toFixed(3)}
            </div>
          </div>
        </div>
        {candidate.score.reasons?.length ? (
          <div className="mt-2 text-[11px] text-base-content/60">
            Reasons: {candidate.score.reasons.join(" · ")}
          </div>
        ) : null}
      </label>
    );
  }

  return (
    <Modal
      open={!!d}
      title={props.tr("Lens DB match review")}
      onClose={props.onClose}
      width="min(980px, 100%)"
      footer={
        d ? (
          <>
            <button onClick={props.onClose} className="text-xs">
              {props.tr("Cancel")}
            </button>
            {canPersist ? (
              <button onClick={props.onPersistNoMatch} className="text-xs">
                {props.tr("Persist no match")}
              </button>
            ) : null}
            {canApply ? (
              <button onClick={props.onApplyMatch} className="text-xs">
                {props.tr("Apply match")}
              </button>
            ) : null}
          </>
        ) : null
      }
    >
      {!d ? null : (
        <>
          <div className="flex flex-wrap items-center gap-3 text-xs text-base-content/70">
            <div>
              Lens group:{" "}
              <span className="font-mono">{String(props.selectedLensGroupId ?? "")}</span>
            </div>
            <div>
              DB: <span className="font-mono">{d.resp.global_db_path}</span>
            </div>
            <div>
              Queries: {d.resp.query_count}
              {d.resp.mixed_queries ? " (mixed)" : ""}
            </div>
            <div>
              Outcome: <span className="font-bold">{d.resp.outcome.status}</span>
            </div>
          </div>

          {d.resp.outcome.status === "no_match" ? (
            <>
              <div className="mt-3 text-xs text-base-content/80">
                {d.resp.outcome.reason}
              </div>
              {d.resp.outcome.guidance?.length ? (
                <ul className="mt-2.5 ml-4 list-disc pl-0 text-xs text-base-content/70">
                  {d.resp.outcome.guidance.map((guidance, index) => (
                    <li key={index}>{guidance}</li>
                  ))}
                </ul>
              ) : null}
            </>
          ) : null}

          {d.resp.outcome.status === "matched" ? (
            <>
              <div className="mt-3 text-xs font-bold">{props.tr("Matched")}</div>
              <div className="mt-2">
                {candidateRow(d, d.resp.outcome.candidate, 0, false)}
              </div>
              {d.resp.outcome.alternatives?.length ? (
                <div className="mt-3">
                  <div className="text-xs font-bold">{props.tr("Alternatives")}</div>
                  <div className="mt-2 flex flex-col gap-2">
                    {d.resp.outcome.alternatives.map((candidate, index) =>
                      candidateRow(d, candidate, index + 1, false)
                    )}
                  </div>
                </div>
              ) : null}
            </>
          ) : null}

          {d.resp.outcome.status === "ambiguous" ? (
            <>
              <div className="mt-3 text-xs text-base-content/80">
                {props.tr(
                  "Multiple compatible matches found. Pick one to apply, or persist a no-match decision."
                )}
              </div>
              {d.resp.outcome.guidance?.length ? (
                <ul className="mt-2.5 ml-4 list-disc pl-0 text-xs text-base-content/70">
                  {d.resp.outcome.guidance.map((guidance, index) => (
                    <li key={index}>{guidance}</li>
                  ))}
                </ul>
              ) : null}
              <div className="mt-3 flex flex-col gap-2">
                {d.resp.outcome.candidates.map((candidate, index) =>
                  candidateRow(d, candidate, index, true)
                )}
              </div>
            </>
          ) : null}
        </>
      )}
    </Modal>
  );
}
