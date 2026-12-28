import React from "react";
import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";

type Props = {
  draft: PhotometricSettingsV1;
  setDraft: React.Dispatch<React.SetStateAction<PhotometricSettingsV1>>;
};

export function RawHdrMotionCheckbox({ draft, setDraft }: Props) {
  const tr = useTr();
  return (
    <div>
      <label className="label cursor-pointer justify-start gap-3">
        <input
          type="checkbox"
          className="checkbox checkbox-sm"
          checked={draft.hdr_raw_motion_rejection === true}
          onChange={(e) => setDraft({ ...draft, hdr_raw_motion_rejection: e.target.checked })}
          aria-describedby="raw-hdr-motion-help"
        />
        <span className="label-text text-base-content/70 text-xs">
          {tr("Reduce motion in RAW brackets")}
        </span>
      </label>
      <p id="raw-hdr-motion-help" className="text-base-content/60 ml-9 text-xs">
        {tr(
          "For registered RAW brackets, use the first image in each bracket as the reference instant. Dark or near-clipped areas may retain motion.",
        )}
      </p>
    </div>
  );
}
