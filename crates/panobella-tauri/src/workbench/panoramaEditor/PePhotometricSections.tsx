/**
 * PE sidebar photometric sections: Tone mapping /
 * Exposure fusion / White balance.
 *
 * Phase-2 semantics: white balance and the tone-map operator/params preview
 * LIVE on the PE canvas — PeCanvas applies the ported engine stages
 * (`photometricPreview.ts`) over the decoded `editor_render_preview` frame
 * with no engine round-trip per edit; the next engine render reconciles
 * exactly. Exposure fusion stays deliberately render-only (live fusion is a
 * multi-image operation the single preview frame cannot express). Each
 * section's enable state reflects the field the render path actually gates
 * on:
 *  - Tone mapping: `photometric.hdr_workflow === "merge_to_hdr"` (the only
 *    workflow under which `photometric.tonemap` reaches the render).
 *  - Exposure fusion: `photometric.exposure_fusion` (plus the HDR-workflow
 *    fusion path for the header dot); Sigma/Algorithm bind
 *    `exposure_fusion_sigma` / `exposure_fusion_algorithm`.
 *  - White balance: `photometric.wb_kelvin` / `wb_tint` (the same panorama
 *    level fields the Exposure panel edits; nothing new invented here).
 *
 * Controls with no engine field (Brightness, Boost shadows,
 * Reduce lights, Auto boost/reduce, Compression) render as grayed
 * placeholders at fixed defaults — they are visibly
 * inert and say so.
 */

import React from "react";
import type { PhotometricSettingsV1, ProjectStateResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { appInvoke } from "../../runtime";
import {
  clampFusionSigma,
  DEFAULT_EXPOSURE_FUSION_SIGMA,
} from "../panels/exposure/photometric/utils";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import { enqueueCoalescedCommit, useCoalescedSlider } from "./useCoalescedSlider";

export type PePhotometricSectionProps = {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
  /** Merged photometric carrying the in-flight slider draft (for the
   * canvas's frontend-only live preview), or null when no gesture is active.
   * Only the preview-backed sliders (WB temperature/tint) report drafts. */
  onPhotometricDraftChange?: (photometric: PhotometricSettingsV1 | null) => void;
};

type Photometric = ProjectStateResponse["project"]["photometric"];
type ToneOperator = NonNullable<PhotometricSettingsV1["tonemap"]>["operator"];

/** Serde defaults of core `ToneMapParams` (hdr.rs) — the display fallback
 * when the project carries no explicit tonemap object (same fallback shape
 * the PostProcess section and the Exposure panel use). */
const TONEMAP_DEFAULTS: NonNullable<PhotometricSettingsV1["tonemap"]> = {
  exposure: 0,
  contrast: 0,
  saturation: 1,
  gamma: 1,
  operator: "classic",
  white_point: 4,
};

const WB_MANUAL_START_KELVIN = 5500;

export function isNeutralWhiteBalance(photometric: Photometric): boolean {
  return photometric.wb_kelvin === 0 && photometric.wb_tint === 0;
}

/** Header enable-dot states: true = the section's processing
 * is active under the current project settings (green dot), false = off
 * (gray dot). Fusion is "on" for either render path — the explicit blend
 * flag or the HDR exposure-fusion workflow. */
export function tonemapSectionEnabled(photometric: Photometric): boolean {
  return photometric.hdr_workflow === "merge_to_hdr";
}

export function fusionSectionEnabled(photometric: Photometric): boolean {
  return photometric.exposure_fusion === true || photometric.hdr_workflow === "exposure_fusion";
}

export function whiteBalanceSectionEnabled(photometric: Photometric): boolean {
  return !isNeutralWhiteBalance(photometric);
}

/** Grayed display row: an engine field for this control does
 * not exist yet, so the row renders a default and stays inert
 * (both visibly and factually — nothing is written to the project). */
function PlaceholderRow(props: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  unit?: string;
  hint: string;
}) {
  return (
    <div className="pe-field-row pe-field-row-placeholder" data-testid="pe-placeholder-row">
      <span className="pe-field-label">{props.label}</span>
      <input
        type="range"
        className="pe-range"
        min={props.min}
        max={props.max}
        step={props.step}
        value={props.value}
        disabled
        aria-label={props.label}
        title={props.hint}
      />
      <PtNumberField
        value={props.value}
        min={props.min}
        max={props.max}
        step={props.step}
        disabled
        onCommit={() => {}}
        title={props.hint}
      />
      {props.unit ? <span className="pe-value">{props.unit}</span> : null}
    </div>
  );
}

/** Photometric read-modify-write race: the latest photometric
 * settings the serialized patch chain has observed, shared by all PE
 * photometric sections. Synced from every render (the window feeds each
 * applied state — and any external refresh — back as new project state) and
 * from every successful patch response (below), so a queued patch always
 * merges onto the freshest photometric instead of the render snapshot
 * captured when it was enqueued. Without this, a coalesced slider commit
 * delayed past gesture end could silently revert a concurrent direct edit
 * (e.g. the "Apply Exposure Fusion" checkbox) and vice versa. */
let latestPhotometric: PhotometricSettingsV1 | null = null;

/** Queued read-modify-write patch: merges `updates` onto the LATEST
 * photometric on the shared coalesced-commit chain (never a captured
 * snapshot), applies the returned project state, and reports whether the
 * backend accepted it (false = already surfaced via onError — the coalesced
 * slider uses this to revert its draft). */
function usePhotometricPatch(
  photometric: Photometric,
  props: PePhotometricSectionProps,
): (updates: Partial<PhotometricSettingsV1>) => Promise<boolean> {
  const { onApplyState, onError } = props;
  // Render sync: runs on every render by design (no deps) — the sections
  // re-render with the store's current project state after every applied
  // patch, so the chain's merge base also tracks edits that did not come
  // through this module.
  React.useEffect(() => {
    latestPhotometric = photometric;
  });
  return React.useCallback(
    (updates: Partial<PhotometricSettingsV1>) =>
      enqueueCoalescedCommit(async () => {
        // Merge onto the latest state the chain has seen; this render's
        // snapshot only bootstraps the very first patch (before the first
        // response lands).
        const base = latestPhotometric ?? photometric;
        try {
          const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
            settings: { ...base, ...updates },
          });
          latestPhotometric = state.project.photometric;
          onApplyState(state);
          return true;
        } catch (error) {
          onError(errorMessage(error));
          return false;
        }
      }),
    // `photometric` participates only as the bootstrap base above; keeping it
    // in the deps preserves the old re-read-per-render closure contract.
    [photometric, onApplyState, onError],
  );
}

/** Tone mapping: Apply toggle + Brightness / Boost
 * shadows / Reduce lights / Auto boost / Compression display parity + the
 * real engine operator dropdown (`photometric.tonemap.operator`). The
 * operator/params preview live on the canvas (phase 2, `photometricPreview.ts`). */
export function PeTonemapSection(props: PePhotometricSectionProps) {
  const tr = useTr();
  const photometric = props.projectState.project.photometric;
  const tonemap = photometric.tonemap ?? TONEMAP_DEFAULTS;
  const applied = tonemapSectionEnabled(photometric);
  const patch = usePhotometricPatch(photometric, props);

  const liveHint = tr(
    "Operator and param changes preview live over the last engine preview frame; the next render reconciles exactly.",
  );
  const placeholderHint = tr(
    "Grayed controls have no engine setting yet, so they cannot change the render.",
  );

  return (
    <div data-testid="pe-tonemap-section">
      <PtCheckbox
        label={tr("Apply tone mapping")}
        checked={applied}
        onChange={(checked) => {
          if (checked) {
            // Materialize the tonemap object alongside the workflow switch so
            // the operator control below reads from stored state, not a
            // display fallback.
            void patch({
              hdr_workflow: "merge_to_hdr",
              tonemap: { ...TONEMAP_DEFAULTS, ...photometric.tonemap },
            });
          } else if (applied) {
            void patch({ hdr_workflow: "none" });
          }
        }}
        title={liveHint}
      />
      <PlaceholderRow
        label={tr("Brightness:")}
        value={0.45}
        min={0}
        max={1}
        step={0.01}
        hint={placeholderHint}
      />
      <PlaceholderRow
        label={tr("Boost shadows:")}
        value={0}
        min={-4}
        max={4}
        step={0.1}
        unit={tr("EV")}
        hint={placeholderHint}
      />
      <PlaceholderRow
        label={tr("Reduce lights:")}
        value={0}
        min={-4}
        max={4}
        step={0.1}
        unit={tr("EV")}
        hint={placeholderHint}
      />
      <PtCheckbox
        label={tr("Auto boost / reduce")}
        checked
        disabled
        onChange={() => {}}
        title={placeholderHint}
      />
      <div className="pe-field-row pe-field-row-placeholder">
        <span className="pe-field-label">{tr("Compression:")}</span>
        <input
          type="range"
          className="pe-range"
          min={0}
          max={1}
          step={0.01}
          value={0.15}
          disabled
          aria-label={tr("Compression:")}
          title={placeholderHint}
        />
        <PtNumberField
          value={0.15}
          min={0}
          max={1}
          step={0.01}
          disabled
          onCommit={() => {}}
          title={placeholderHint}
        />
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Tone mapper operator")}</span>
        <PtDropdown
          value={tonemap.operator ?? "classic"}
          options={[
            { value: "classic", label: tr("Classic (historical pipeline)") },
            { value: "extended_reinhard", label: tr("Extended Reinhard") },
            { value: "filmic_hable", label: tr("Filmic (Hable)") },
          ]}
          onChange={(value) =>
            void patch({ tonemap: { ...tonemap, operator: value as ToneOperator } })
          }
        />
      </div>
      <div className="pe-disclosure">ⓘ {liveHint}</div>
      <div className="pe-disclosure">ⓘ {placeholderHint}</div>
    </div>
  );
}

/** Exposure fusion: Apply toggle + Brightness / Boost
 * shadows / Reduce lights placeholders + the real Sigma and
 * Algorithm fields. */
export function PeExposureFusionSection(props: PePhotometricSectionProps) {
  const tr = useTr();
  const photometric = props.projectState.project.photometric;
  const applied = photometric.exposure_fusion === true;
  const sigma = photometric.exposure_fusion_sigma ?? DEFAULT_EXPOSURE_FUSION_SIGMA;
  const patch = usePhotometricPatch(photometric, props);

  const placeholderHint = tr(
    "Grayed controls have no engine setting yet, so they cannot change the render.",
  );

  const setSigma = (value: number) => patch({ exposure_fusion_sigma: clampFusionSigma(value) });

  // One drag = one backend commit (fusion has no live canvas preview —
  // the draft only keeps the slider display stable while dragging). The
  // patch's accept/reject result feeds the hook's revert-on-failure path.
  const sigmaSlider = useCoalescedSlider({
    value: sigma,
    commit: setSigma,
  });

  return (
    <div data-testid="pe-exposure-fusion-section">
      <PtCheckbox
        label={tr("Apply Exposure Fusion")}
        checked={applied}
        onChange={(checked) => void patch({ exposure_fusion: checked })}
        title={tr(
          "Applies at the next render; the Panorama Editor canvas does not preview it yet.",
        )}
      />
      <PlaceholderRow
        label={tr("Brightness:")}
        value={0.5}
        min={0}
        max={1}
        step={0.01}
        hint={placeholderHint}
      />
      <PlaceholderRow
        label={tr("Boost shadows:")}
        value={0}
        min={-4}
        max={4}
        step={0.1}
        unit={tr("EV")}
        hint={placeholderHint}
      />
      <PlaceholderRow
        label={tr("Reduce lights:")}
        value={0}
        min={-4}
        max={4}
        step={0.1}
        unit={tr("EV")}
        hint={placeholderHint}
      />
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Sigma:")}</span>
        <input
          type="range"
          className="pe-range"
          min={0.01}
          max={1}
          step={0.01}
          {...sigmaSlider.sliderProps}
          aria-label={tr("Sigma:")}
        />
        <PtNumberField
          value={sigma}
          min={0.01}
          max={1}
          step={0.05}
          title={tr(
            "Strength of the exposure-fusion merge (0.01-1): a low sigma uses only the best-exposed pixels; a higher sigma merges more gradually, slightly reducing contrast.",
          )}
          onCommit={setSigma}
        />
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Algorithm:")}</span>
        <PtDropdown
          value={photometric.exposure_fusion_algorithm ?? "default"}
          options={[{ value: "default", label: tr("Default") }]}
          onChange={() => void patch({ exposure_fusion_algorithm: "default" })}
          title={tr("Fusion algorithm variant. Only the default algorithm exists.")}
        />
      </div>
      <div className="pe-disclosure">
        ⓘ {tr("Applies at the next render; the Panorama Editor canvas does not preview it yet.")}
      </div>
      <div className="pe-disclosure">
        ⓘ{" "}
        {tr(
          "When off, exposure fusion can still auto-enable on high-dynamic-range inputs (exposure_fusion_auto, ADR-0012) — the Exposure panel owns that default.",
        )}
      </div>
    </div>
  );
}

/** White balance: Automatic toggle ↔ manual
 * Temperature (K) / Tint, bound to `photometric.wb_kelvin` / `wb_tint`. */
export function PeWhiteBalanceSection(props: PePhotometricSectionProps) {
  const tr = useTr();
  const photometric = props.projectState.project.photometric;
  const automatic = isNeutralWhiteBalance(photometric);
  const patch = usePhotometricPatch(photometric, props);

  const automaticHint = tr("Use the white balance already applied by the camera or RAW decoder.");
  const kelvinValue = photometric.wb_kelvin || WB_MANUAL_START_KELVIN;

  const setKelvin = (value: number) => {
    const kelvin = Math.round(Math.max(1000, Math.min(40000, value)));
    return patch({ wb_kelvin: kelvin });
  };
  const setTint = (value: number) => {
    return patch({ wb_tint: Math.max(-1, Math.min(1, value)) });
  };

  // One drag = one backend commit; the draft rides the frontend-only
  // live preview (the merged photometric reports the pending kelvin/tint so
  // `photometricPreview.ts` shows the delta while the drag is in flight).
  const kelvinSlider = useCoalescedSlider({
    value: kelvinValue,
    commit: setKelvin,
    onDraftPreview: (value) =>
      props.onPhotometricDraftChange?.(
        value === null
          ? null
          : { ...photometric, wb_kelvin: Math.round(Math.max(1000, Math.min(40000, value))) },
      ),
  });
  const tintSlider = useCoalescedSlider({
    value: photometric.wb_tint ?? 0,
    commit: setTint,
    onDraftPreview: (value) =>
      props.onPhotometricDraftChange?.(
        value === null ? null : { ...photometric, wb_tint: Math.max(-1, Math.min(1, value)) },
      ),
  });

  return (
    <div data-testid="pe-white-balance-section">
      <PtCheckbox
        label={tr("Automatic")}
        checked={automatic}
        onChange={(checked) =>
          void patch({ wb_kelvin: checked ? 0 : WB_MANUAL_START_KELVIN, wb_tint: 0 })
        }
        title={automaticHint}
      />
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Temperature:")}</span>
        <input
          type="range"
          className="pe-range"
          min={1000}
          max={40000}
          step={50}
          {...kelvinSlider.sliderProps}
          disabled={automatic}
          aria-label={tr("Temperature:")}
        />
        <PtNumberField
          value={kelvinValue}
          min={1000}
          max={40000}
          step={100}
          disabled={automatic}
          title={tr("Color temperature in Kelvin (1000-40000).")}
          onCommit={setKelvin}
        />
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Tint:")}</span>
        <input
          type="range"
          className="pe-range"
          min={-1}
          max={1}
          step={0.01}
          {...tintSlider.sliderProps}
          disabled={automatic}
          aria-label={tr("Tint:")}
        />
        <PtNumberField
          value={photometric.wb_tint}
          min={-1}
          max={1}
          step={0.01}
          disabled={automatic}
          title={tr("Green-magenta tint (-1 to 1).")}
          onCommit={setTint}
        />
      </div>
      <div className="pe-disclosure">
        ⓘ{" "}
        {tr(
          "Temperature and tint preview live over the last engine preview frame (exact gain delta); the next render reconciles.",
        )}
      </div>
      <div className="pe-disclosure">ⓘ {automaticHint}</div>
    </div>
  );
}
