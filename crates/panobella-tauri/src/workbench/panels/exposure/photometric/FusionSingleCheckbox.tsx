import React from "react";
import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";

type FusionSingleCheckboxProps = {
  draft: PhotometricSettingsV1;
  setDraft: React.Dispatch<React.SetStateAction<PhotometricSettingsV1>>;
};

/**
 * Fusion-single toggle (`exposurefusesinglebrackets`, "Enable Exposure
 * Fusion for single exposures"): a fusion MODIFIER, not an independent mode —
 * requires exposure fusion and is inert on bracketed projects (engine-side
 * predicate `PanobellaProjectV1::fusion_single_effective`). Extracted from
 * sections.tsx to keep that file under its guardrail size ceiling.
 */
export function FusionSingleCheckbox({ draft, setDraft }: FusionSingleCheckboxProps) {
  const tr = useTr();
  return (
    <label
      className="label cursor-pointer justify-start gap-3"
      title={tr(
        "Creates artificial darker and brighter copies (+/-1 EV) of each non-bracketed image and fuses them, increasing visible detail in shadows and highlights, similar to tone mapping. Requires exposure fusion; ignored on projects with bracket groups.",
      )}
    >
      <input
        type="checkbox"
        className="checkbox checkbox-sm"
        checked={draft.exposure_fusion_single === true}
        onChange={(e) =>
          setDraft({
            ...draft,
            exposure_fusion_single: e.target.checked,
          })
        }
      />
      <span className="label-text text-base-content/70 text-xs">
        {tr("Enable Exposure Fusion for single exposures")}
      </span>
    </label>
  );
}
