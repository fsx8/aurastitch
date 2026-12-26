import React from "react";
import type { PhotometricSettingsV1 } from "../../../../app/types";
import { useTr } from "../../../../i18n";

export type RawDraftSetter = React.Dispatch<React.SetStateAction<PhotometricSettingsV1>>;

// Serde defaults of core::raw::RawPreprocessParams (ADR-0013): the bools
// predate the strength/mode upgrade and carry no serde default, while the
// newer fields default to the legacy behavior.
const RAW_PREPROCESS_DEFAULTS = {
  noise_reduction: false,
  ca_removal: false,
  noise_reduction_strength: "Legacy" as "Legacy" | "Off" | "Low" | "Medium" | "High",
  ca_mode: "LegacyFixed" as "LegacyFixed" | "Adaptive" | "Manual",
  ca_manual_scales: { r: 0, b: 0 },
  highlight_recovery: false,
};

// The legacy fixed radial scales as persisted offsets (sampling scale is
// 1 + offset): red +0.0005, blue -0.0005 (k_r = 1.0005, k_b = 0.9995). Used
// to seed the Manual inputs when the project never stored explicit scales.
const RAW_CA_LEGACY_SCALE_OFFSETS = { r: 0.0005, b: -0.0005 };

/**
 * "RAW Preprocess" tab (ADR-0013): noise-reduction
 * strength, chromatic-aberration strategy (+ manual per-channel scales), and
 * highlight recovery. The legacy bools only govern their `Legacy*` defaults —
 * explicit strength/mode levels take precedence inside `RawProcessor`, so the
 * checkboxes are shown exactly when they have an effect. Defaults mirror the
 * persisted serde state; nothing is written unless the user edits.
 */
export function RawPreprocessSection(props: {
  draft: PhotometricSettingsV1;
  setDraft: RawDraftSetter;
}) {
  const { draft, setDraft } = props;
  const tr = useTr();
  // Merge over the serde defaults: pre-upgrade projects serialize
  // raw_preprocess without the newer fields, and an undefined `checked`
  // would render the checkboxes uncontrolled until the first edit.
  const stored = { ...RAW_PREPROCESS_DEFAULTS, ...(draft.raw_preprocess ?? {}) };
  const strength =
    stored.noise_reduction_strength ?? RAW_PREPROCESS_DEFAULTS.noise_reduction_strength;
  const caMode = stored.ca_mode ?? RAW_PREPROCESS_DEFAULTS.ca_mode;
  const manualScales = stored.ca_manual_scales ?? RAW_PREPROCESS_DEFAULTS.ca_manual_scales;

  const setRaw = (patch: Partial<NonNullable<PhotometricSettingsV1["raw_preprocess"]>>) =>
    setDraft({
      ...draft,
      raw_preprocess: {
        ...RAW_PREPROCESS_DEFAULTS,
        ...stored,
        ...patch,
      },
    });

  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">RAW Preprocess</div>
      <div className="text-base-content/60 mb-3 text-xs">
        {tr("Affects RAW/DNG source decoding at align and render.")}
      </div>
      <div className="space-y-2">
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">
            {tr("Noise reduction strength")}
          </span>
          <select
            className="select select-bordered mt-1 w-full"
            value={strength}
            onChange={(e) =>
              setRaw({ noise_reduction_strength: e.target.value as typeof strength })
            }
            title={tr(
              "Legacy preserves the historical fixed-strength median filter (the checkbox below); the other levels opt into the deterministic edge-aware filter.",
            )}
          >
            <option value="Legacy">{tr("Legacy (fixed median, default)")}</option>
            <option value="Off">Off</option>
            <option value="Low">{tr("Low")}</option>
            <option value="Medium">{tr("Medium")}</option>
            <option value="High">{tr("High")}</option>
          </select>
        </label>
        {strength === "Legacy" ? (
          <label className="label cursor-pointer justify-start gap-3">
            <input
              type="checkbox"
              className="checkbox checkbox-sm"
              checked={stored.noise_reduction}
              onChange={(e) => setRaw({ noise_reduction: e.target.checked })}
            />
            <span className="label-text text-base-content/70 text-xs">{tr("Noise reduction")}</span>
          </label>
        ) : null}
        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">
            {tr("Chromatic aberration mode")}
          </span>
          <select
            className="select select-bordered mt-1 w-full"
            value={caMode}
            onChange={(e) => {
              const nextMode = e.target.value as typeof caMode;
              // First switch to Manual: seed the scale offsets with the
              // legacy fixed scales when the project never stored explicit
              // ones (0/0 would be a silent no-op).
              const seedScales =
                nextMode === "Manual" &&
                (stored.ca_manual_scales == null ||
                  (stored.ca_manual_scales.r === 0 && stored.ca_manual_scales.b === 0))
                  ? RAW_CA_LEGACY_SCALE_OFFSETS
                  : stored.ca_manual_scales;
              setRaw({
                ca_mode: nextMode,
                ...(seedScales ? { ca_manual_scales: seedScales } : {}),
              });
            }}
            title={tr(
              "Legacy preserves the historical fixed radial scales (the checkbox below); Adaptive estimates per-channel scales from the image; Manual applies explicit red/blue scale offsets.",
            )}
          >
            <option value="LegacyFixed">{tr("Legacy (fixed scales, default)")}</option>
            <option value="Adaptive">{tr("Adaptive")}</option>
            <option value="Manual">Manual</option>
          </select>
        </label>
        {caMode === "LegacyFixed" ? (
          <label className="label cursor-pointer justify-start gap-3">
            <input
              type="checkbox"
              className="checkbox checkbox-sm"
              checked={stored.ca_removal}
              onChange={(e) => setRaw({ ca_removal: e.target.checked })}
            />
            <span className="label-text text-base-content/70 text-xs">{tr("CA removal")}</span>
          </label>
        ) : null}
        {caMode === "Manual" ? (
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="form-control">
              <span className="label-text text-base-content/70 text-xs">
                {tr("Red scale offset")}
              </span>
              <input
                type="number"
                className="input input-bordered mt-1 w-full"
                step="0.0001"
                value={manualScales.r}
                onChange={(e) =>
                  setRaw({ ca_manual_scales: { ...manualScales, r: Number(e.target.value) } })
                }
                title={tr(
                  "Sampling scale is 1 + offset; the legacy fixed scales are +0.0005 (red) and -0.0005 (blue).",
                )}
              />
            </label>
            <label className="form-control">
              <span className="label-text text-base-content/70 text-xs">
                {tr("Blue scale offset")}
              </span>
              <input
                type="number"
                className="input input-bordered mt-1 w-full"
                step="0.0001"
                value={manualScales.b}
                onChange={(e) =>
                  setRaw({ ca_manual_scales: { ...manualScales, b: Number(e.target.value) } })
                }
                title={tr(
                  "Sampling scale is 1 + offset; the legacy fixed scales are +0.0005 (red) and -0.0005 (blue).",
                )}
              />
            </label>
          </div>
        ) : null}
        <label className="label cursor-pointer justify-start gap-3">
          <input
            type="checkbox"
            className="checkbox checkbox-sm"
            checked={stored.highlight_recovery}
            onChange={(e) => setRaw({ highlight_recovery: e.target.checked })}
            title={tr(
              "Reconstructs clipped highlights before demosaic from unclipped neighbor channels. Opt-in; default off.",
            )}
          />
          <span className="label-text text-base-content/70 text-xs">
            {tr("Highlight recovery")}
          </span>
        </label>
      </div>
    </section>
  );
}
