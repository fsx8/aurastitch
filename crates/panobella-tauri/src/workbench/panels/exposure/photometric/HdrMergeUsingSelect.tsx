import React from "react";
import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";
import { parseHdrMergeUsing } from "./utils";

type HdrMergeUsingSelectProps = {
  draft: PhotometricSettingsV1;
  setDraft: React.Dispatch<React.SetStateAction<PhotometricSettingsV1>>;
};

/**
 * "Merge the exposure planes using:". Only
 * meaningful without a bracket pre-merge — the two HDR arms are opposites,
 * so the selector is inert while an hdr_workflow mode runs. Merging itself
 * additionally requires the Create tab's HDR exposure planes output to be
 * enabled (project validation enforces both). Extracted from sections.tsx to
 * keep that file under its guardrail size ceiling.
 */
export function HdrMergeUsingSelect({ draft, setDraft }: HdrMergeUsingSelectProps) {
  const tr = useTr();
  return (
    <label className="form-control mb-3">
      <span className="label-text text-base-content/70 text-xs">
        {tr("Merge the exposure planes using:")}
      </span>
      <select
        className="select select-bordered mt-1 w-full"
        value={draft.hdr_merge_using ?? ""}
        disabled={(draft.hdr_workflow ?? "none") !== "none"}
        onChange={(e) =>
          setDraft({ ...draft, hdr_merge_using: parseHdrMergeUsing(e.target.value) })
        }
        title={tr(
          "How HDR exposure planes are combined when the Create tab enables HDR exposure planes. True HDR merges the planes into a float radiance panorama; Exposure Fusion merges them directly into a tone-mapped low dynamic range image. Off keeps the planes as saved artifacts without merging.",
        )}
      >
        <option value="">{tr("(off — save planes without merging)")}</option>
        <option value="true_hdr">{tr("True HDR")}</option>
        <option value="exposure_fusion">{tr("Exposure Fusion")}</option>
      </select>
    </label>
  );
}
