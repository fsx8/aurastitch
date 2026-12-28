import type { PhotometricSettingsV1 } from "../../../../app/types";
import type { DraftSetter } from "./sections";

type SeamPlacementSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
};

export function SeamPlacementSection({ draft, setDraft }: SeamPlacementSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Seam Placement</div>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Seam finder</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.seam === "off" ? "off" : draft.seam_mode}
          onChange={(e) => {
            const mode = e.target.value;
            setDraft(
              mode === "off"
                ? { ...draft, seam: "off" }
                : { ...draft, seam: "on", seam_mode: mode },
            );
          }}
        >
          <option value="off">Off (Blend overlaps)</option>
          <option value="graphcut">Graph Cut (Optimum)</option>
          {draft.seam !== "off" && draft.seam_mode !== "graphcut" ? (
            <option value={draft.seam_mode}>{draft.seam_mode}</option>
          ) : null}
        </select>
      </label>
      <label className="label mb-3 cursor-pointer justify-start gap-3">
        <input
          type="checkbox"
          className="checkbox checkbox-sm"
          checked={draft.seam_align === true}
          disabled={draft.seam === "off"}
          onChange={(e) => setDraft({ ...draft, seam_align: e.target.checked })}
        />
        <span className="label-text text-base-content/70 text-xs">Align photos along seams</span>
      </label>
      <label className="label mb-3 cursor-pointer justify-start gap-3">
        <input
          type="checkbox"
          className="checkbox checkbox-sm"
          checked={draft.seam_level === true}
          disabled={draft.seam === "off"}
          onChange={(e) => setDraft({ ...draft, seam_level: e.target.checked })}
        />
        <span className="label-text text-base-content/70 text-xs">
          Even out brightness along seams
        </span>
      </label>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Motion deghosting</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.deghost ?? "off"}
          onChange={(e) =>
            setDraft({ ...draft, deghost: e.target.value as PhotometricSettingsV1["deghost"] })
          }
        >
          <option value="off">Off</option>
          <option value="auto">Automatic</option>
          <option value="on">Per-pixel</option>
        </select>
      </label>
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">Priority weight</span>
          <input
            type="number"
            className="input input-bordered mt-1 w-full"
            value={draft.seam_priority_weight}
            step="0.1"
            onChange={(e) => setDraft({ ...draft, seam_priority_weight: Number(e.target.value) })}
          />
        </label>
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">Smoothness weight</span>
          <input
            type="number"
            className="input input-bordered mt-1 w-full"
            value={draft.seam_smoothness_weight}
            step="0.01"
            onChange={(e) => setDraft({ ...draft, seam_smoothness_weight: Number(e.target.value) })}
          />
        </label>
      </div>
    </section>
  );
}
