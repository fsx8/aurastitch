import React from "react";
import type {
  LensGroupV1,
  PhotometricSettingsV1,
  ProjectImageV1,
  ProjectOptimizeV1,
} from "../../../../app/types";
import { useTr } from "../../../../i18n";
import { fileName } from "../../../../lib/tabShared";
import { FusionSingleCheckbox } from "./FusionSingleCheckbox";
import { HdrMergeUsingSelect } from "./HdrMergeUsingSelect";
import { RawHdrMotionCheckbox } from "./RawHdrMotionCheckbox";
import {
  clampFusionSigma,
  parseFusionAlgorithm,
  parseHdrWorkflow,
  parseScanDirection,
  rollingShutterNotice,
  withRollingShutterEnabled,
} from "./utils";
import { VignetteCurvePreview } from "./VignetteCurvePreview";

export type DraftSetter = React.Dispatch<React.SetStateAction<PhotometricSettingsV1>>;
export type OptimizeSetter = React.Dispatch<React.SetStateAction<ProjectOptimizeV1>>;

type ExposureSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
  images: ProjectImageV1[];
};

export function ExposureSection({ draft, setDraft, images }: ExposureSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Exposure</div>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Compensation</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.exposure_comp}
          onChange={(e) => setDraft({ ...draft, exposure_comp: e.target.value })}
        >
          <option value="off">Off</option>
          <option value="on">On</option>
          <option value="strong">Strong</option>
        </select>
      </label>
      <label className="form-control">
        <span className="label-text text-base-content/70 text-xs">Mode</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.exposure_mode}
          onChange={(e) => setDraft({ ...draft, exposure_mode: e.target.value })}
        >
          <option value="scalar">Scalar (Luma only)</option>
          <option value="rgb">RGB (Color channels independent)</option>
        </select>
      </label>
      <label className="form-control mt-3">
        <span className="label-text text-base-content/70 text-xs">Reference Image</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.exposure_reference_id ?? ""}
          onChange={(e) => {
            const value = String(e.target.value);
            setDraft({ ...draft, exposure_reference_id: value === "" ? null : Number(value) });
          }}
        >
          <option value="">Auto</option>
          {images.map((image) => (
            <option key={image.id} value={image.id}>
              {image.id}: {fileName(image.image.path)}
            </option>
          ))}
        </select>
      </label>
    </section>
  );
}

type WhiteBalanceSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
};

export function WhiteBalanceSection({ draft, setDraft }: WhiteBalanceSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">White Balance</div>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Temperature (Kelvin)</span>
        <input
          type="number"
          className="input input-bordered mt-1 w-full"
          min={1000}
          max={40000}
          value={draft.wb_kelvin}
          onChange={(e) => setDraft({ ...draft, wb_kelvin: Number(e.target.value) })}
        />
      </label>
      <label className="form-control">
        <span className="label-text text-base-content/70 text-xs">Tint (-1 to 1)</span>
        <input
          type="range"
          className="range range-primary mt-2 w-full"
          min={-1}
          max={1}
          step={0.01}
          value={draft.wb_tint}
          onChange={(e) => setDraft({ ...draft, wb_tint: Number(e.target.value) })}
        />
        <div className="text-base-content/60 mt-1 text-center text-[10px]">
          {draft.wb_tint.toFixed(2)}
        </div>
      </label>
    </section>
  );
}

type HdrWorkflowSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
  onAutoDetectBrackets: () => void;
};

export function HdrWorkflowSection({
  draft,
  setDraft,
  onAutoDetectBrackets,
}: HdrWorkflowSectionProps) {
  const tr = useTr();
  // Tone-map defaults mirror the persisted ToneMapParams serde defaults
  // (hdr.rs): classic operator, white-point shoulder 4.
  const tonemapDefaults = {
    exposure: 0,
    contrast: 1,
    saturation: 1,
    gamma: 2.2,
    operator: "classic" as const,
    white_point: 4,
  };
  const tonemap = draft.tonemap ?? tonemapDefaults;
  const operator = tonemap.operator ?? "classic";

  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">HDR Workflow</div>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Mode</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.hdr_workflow ?? "none"}
          onChange={(e) => setDraft({ ...draft, hdr_workflow: parseHdrWorkflow(e.target.value) })}
        >
          <option value="none">None</option>
          <option value="merge_to_hdr">Merge To HDR (Radiance)</option>
          <option value="exposure_fusion">Exposure Fusion</option>
        </select>
      </label>
      <HdrMergeUsingSelect draft={draft} setDraft={setDraft} />
      <div className="flex flex-wrap gap-2">
        <button className="btn btn-outline btn-sm" onClick={onAutoDetectBrackets}>
          Auto-detect Brackets
        </button>
      </div>

      {(draft.hdr_workflow ?? "none") === "exposure_fusion" ? (
        <div className="mt-4 space-y-3">
          <div className="text-base-content/70 text-xs font-semibold">Exposure Fusion</div>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Sigma (0.01 - 1)</span>
            <input
              type="number"
              className="input input-bordered mt-1 w-full"
              min={0.01}
              max={1}
              step="0.05"
              value={draft.exposure_fusion_sigma ?? 0.2}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  exposure_fusion_sigma: clampFusionSigma(Number(e.target.value)),
                })
              }
              title={tr(
                "Strength of the algorithm. At a low sigma only the best exposed pixels are used; a higher value creates a more gradual merge, slightly reducing contrast. Engine default: 0.2.",
              )}
            />
          </label>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Algorithm</span>
            <select
              className="select select-bordered mt-1 w-full"
              value={draft.exposure_fusion_algorithm ?? "default"}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  exposure_fusion_algorithm: parseFusionAlgorithm(e.target.value),
                })
              }
              title={tr(
                "Fusion algorithm variant. Only the default AuraStitch algorithm exists today.",
              )}
            >
              <option value="default">Default</option>
            </select>
          </label>
          <FusionSingleCheckbox draft={draft} setDraft={setDraft} />
        </div>
      ) : null}

      {(draft.hdr_workflow ?? "none") === "merge_to_hdr" ? (
        <div className="mt-4 space-y-3">
          <RawHdrMotionCheckbox draft={draft} setDraft={setDraft} />
          <div className="text-base-content/70 text-xs font-semibold">Tone Mapping</div>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">
              {tr("Tone mapper operator")}
            </span>
            <select
              className="select select-bordered mt-1 w-full"
              value={operator}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  tonemap: { ...tonemap, operator: e.target.value as typeof operator },
                })
              }
            >
              <option value="classic">{tr("Classic (historical pipeline)")}</option>
              <option value="extended_reinhard">{tr("Extended Reinhard")}</option>
              <option value="filmic_hable">{tr("Filmic (Hable)")}</option>
            </select>
          </label>
          {operator === "extended_reinhard" ? (
            <label className="form-control">
              <span className="label-text text-base-content/70 text-xs">{tr("White point")}</span>
              <input
                type="number"
                className="input input-bordered mt-1 w-full"
                min={0.1}
                max={100}
                step="0.1"
                value={tonemap.white_point ?? 4}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    tonemap: { ...tonemap, white_point: Number(e.target.value) },
                  })
                }
                title={tr(
                  "Scene-linear input value that maps to display 1.0 (Extended Reinhard shoulder; range 0.1-100).",
                )}
              />
            </label>
          ) : null}
          {(["exposure", "contrast", "saturation", "gamma"] as const).map((key) => (
            <label key={key} className="form-control">
              <span className="label-text text-base-content/70 text-xs capitalize">{key}</span>
              <input
                type="number"
                className="input input-bordered mt-1 w-full"
                step={key === "gamma" ? "0.1" : key === "exposure" ? "0.1" : "0.05"}
                value={tonemap[key] ?? (key === "gamma" ? 2.2 : key === "exposure" ? 0 : 1)}
                onChange={(e) =>
                  setDraft({
                    ...draft,
                    tonemap: { ...tonemap, [key]: Number(e.target.value) },
                  })
                }
              />
            </label>
          ))}
        </div>
      ) : null}
    </section>
  );
}

type VignettingSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
  optDraft: ProjectOptimizeV1;
  setOptDraft: OptimizeSetter;
  lensGroups: LensGroupV1[];
};

export function VignettingSection({
  draft,
  setDraft,
  optDraft,
  setOptDraft,
  lensGroups,
}: VignettingSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Vignetting Correction</div>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Strength</span>
        <input
          type="number"
          className="input input-bordered mt-1 w-full"
          step="0.05"
          value={draft.vignetting_strength ?? 1}
          onChange={(e) => setDraft({ ...draft, vignetting_strength: Number(e.target.value) })}
        />
      </label>
      <label className="form-control mb-3">
        <span className="label-text text-base-content/70 text-xs">Mode</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={optDraft.vignetting}
          onChange={(e) => setOptDraft({ ...optDraft, vignetting: e.target.value })}
        >
          <option value="off">Off</option>
          <option value="on">On (Use calibrated values)</option>
          <option value="estimate">Estimate (From overlaps)</option>
        </select>
      </label>
      {optDraft.vignetting === "estimate" ? (
        <div className="grid gap-3 sm:grid-cols-2">
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Terms</span>
            <select
              className="select select-bordered mt-1 w-full"
              value={optDraft.vignetting_terms}
              onChange={(e) =>
                setOptDraft({ ...optDraft, vignetting_terms: Number(e.target.value) })
              }
            >
              <option value={2}>2 (r^2, r^4)</option>
              <option value={3}>3 (r^2, r^4, r^6)</option>
            </select>
          </label>
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Regularization</span>
            <input
              type="number"
              className="input input-bordered mt-1 w-full"
              step="0.01"
              value={optDraft.vignetting_lambda}
              onChange={(e) =>
                setOptDraft({ ...optDraft, vignetting_lambda: Number(e.target.value) })
              }
            />
          </label>
        </div>
      ) : null}
      {lensGroups.length > 0 ? (
        <div className="mt-4">
          <div className="text-base-content/60 mb-2 text-xs">Curve Previews:</div>
          <div className="flex flex-col gap-2">
            {lensGroups.map((group) => (
              <VignetteCurvePreview key={group.id} lensGroupId={group.id} />
            ))}
          </div>
        </div>
      ) : null}
    </section>
  );
}

type BlendingSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
};

export function BlendingSection({ draft, setDraft }: BlendingSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Blending</div>
      <label className="form-control">
        <span className="label-text text-base-content/70 text-xs">Blend mode / adapter</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.blend}
          onChange={(e) => setDraft({ ...draft, blend: e.target.value })}
        >
          <option value="feather">Feather</option>
          <option value="multiband">Multiband</option>
          <option value="gradient">Gradient (8-bit output)</option>
          {draft.blend.startsWith("blend:") ? (
            <option value={draft.blend}>{draft.blend}</option>
          ) : null}
        </select>
      </label>
      <div className="text-base-content/60 mt-2 text-xs">
        External blend adapters use ids like <code>blend:enblend-v1</code>. Full inventory and
        pinning live in the Plugins &amp; adapters panel.
      </div>
    </section>
  );
}

type MaskingBehaviorSectionProps = {
  draft: PhotometricSettingsV1;
  setDraft: DraftSetter;
};

export function MaskingBehaviorSection({ draft, setDraft }: MaskingBehaviorSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Masking Behavior</div>
      <label className="form-control">
        <span className="label-text text-base-content/70 text-xs">Exclude mask (Red) mode</span>
        <select
          className="select select-bordered mt-1 w-full"
          value={draft.mask_behavior}
          onChange={(e) => setDraft({ ...draft, mask_behavior: e.target.value })}
        >
          <option value="transparent">Transparent (Creates holes)</option>
          <option value="seam_only">Seam-only (Guide seams, no holes)</option>
        </select>
      </label>
    </section>
  );
}

type BundleAdjustmentSectionProps = {
  optDraft: ProjectOptimizeV1;
  setOptDraft: OptimizeSetter;
};

export function BundleAdjustmentSection({ optDraft, setOptDraft }: BundleAdjustmentSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">Bundle Adjustment</div>
      <div className="space-y-2">
        <label className="label cursor-pointer justify-start gap-3">
          <input
            type="checkbox"
            className="checkbox checkbox-sm"
            checked={optDraft.optimize_poses}
            onChange={(e) => setOptDraft({ ...optDraft, optimize_poses: e.target.checked })}
          />
          <span className="label-text text-base-content/70 text-xs">Optimize Poses</span>
        </label>
        <label className="label cursor-pointer justify-start gap-3">
          <input
            type="checkbox"
            className="checkbox checkbox-sm"
            checked={optDraft.optimize_viewpoint}
            onChange={(e) => setOptDraft({ ...optDraft, optimize_viewpoint: e.target.checked })}
          />
          <span className="label-text text-base-content/70 text-xs">Optimize Viewpoint</span>
        </label>
      </div>
      {optDraft.optimize_viewpoint ? (
        <label className="form-control mt-3">
          <span className="label-text text-base-content/70 text-xs">Viewpoint Plane</span>
          <select
            className="select select-bordered mt-1 w-full"
            value={optDraft.viewpoint_plane_axis}
            onChange={(e) => setOptDraft({ ...optDraft, viewpoint_plane_axis: e.target.value })}
          >
            <option value="y">Ground Plane (Nadir / Y)</option>
            <option value="z">Front Wall (Z)</option>
            <option value="x">Side Wall (X)</option>
          </select>
        </label>
      ) : null}
    </section>
  );
}

type RollingShutterSectionProps = {
  optDraft: ProjectOptimizeV1;
  setOptDraft: OptimizeSetter;
};

const ROLLING_SHUTTER_AXES: ReadonlyArray<{
  label: string;
  key: "yaw_rad" | "pitch_rad" | "roll_rad";
}> = [
  { label: "Yaw (rad)", key: "yaw_rad" },
  { label: "Pitch (rad)", key: "pitch_rad" },
  { label: "Roll (rad)", key: "roll_rad" },
];

export function RollingShutterSection({ optDraft, setOptDraft }: RollingShutterSectionProps) {
  const notice = rollingShutterNotice(optDraft);
  const rollingShutter = optDraft.rolling_shutter_default;

  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="text-base-content mb-3 text-sm font-semibold">
        Rolling Shutter (Experimental)
      </div>
      <label className="label cursor-pointer justify-start gap-3">
        <input
          type="checkbox"
          className="checkbox checkbox-sm"
          checked={!!rollingShutter?.enabled}
          onChange={(e) => setOptDraft(withRollingShutterEnabled(optDraft, e.target.checked))}
        />
        <span className="label-text text-base-content/70 text-xs">
          Enable rolling shutter default
        </span>
      </label>

      {rollingShutter?.enabled ? (
        <div className="mt-3 space-y-3">
          <label className="form-control">
            <span className="label-text text-base-content/70 text-xs">Scan direction</span>
            <select
              className="select select-bordered mt-1 w-full"
              value={rollingShutter.scan_direction}
              onChange={(e) =>
                setOptDraft({
                  ...optDraft,
                  rolling_shutter_default: {
                    ...rollingShutter,
                    scan_direction: parseScanDirection(e.target.value),
                  },
                })
              }
            >
              <option value="top_to_bottom">Top to Bottom</option>
              <option value="bottom_to_top">Bottom to Top</option>
            </select>
          </label>

          <div className="grid gap-3 sm:grid-cols-3">
            {ROLLING_SHUTTER_AXES.map(({ label, key }) => (
              <label key={key} className="form-control">
                <span className="label-text text-base-content/70 text-xs">{label}</span>
                <input
                  type="number"
                  className="input input-bordered mt-1 w-full"
                  step="0.01"
                  min={-0.5}
                  max={0.5}
                  value={rollingShutter[key]}
                  onChange={(e) =>
                    setOptDraft({
                      ...optDraft,
                      rolling_shutter_default: {
                        ...rollingShutter,
                        [key]: Number(e.target.value),
                      },
                    })
                  }
                />
              </label>
            ))}
          </div>

          <label className="label cursor-pointer justify-start gap-3">
            <input
              type="checkbox"
              className="checkbox checkbox-sm"
              checked={optDraft.optimize_rolling_shutter}
              onChange={(e) =>
                setOptDraft({ ...optDraft, optimize_rolling_shutter: e.target.checked })
              }
            />
            <span className="label-text text-base-content/70 text-xs">
              Optimize rolling shutter parameters during BA
            </span>
          </label>

          {notice ? (
            <div
              className={
                notice.level === "error"
                  ? "alert alert-error py-2 text-xs"
                  : "alert alert-warning py-2 text-xs"
              }
            >
              {notice.message}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}
