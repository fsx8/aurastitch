import React from "react";
import { useAppStore } from "../../app/store";
import type {
  PanobellaProjectV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
  ProjectStateResponse,
} from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { PtButton } from "../widgets/PtButton";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Exposure and color adjustment settings dialog.
 *
 * Backing: "Optimize brightness" maps
 * `photometric.exposure_comp` (off/on/strong), "Optimize white balance" maps
 * `photometric.exposure_mode` (scalar = per-frame gains, rgb = per-channel
 * gains i.e. color cast correction), "Optimize lens flare" has no engine
 * model anywhere (disabled), the per-image checklist maps
 * `photometric.excluded_images` (checked = participates in the exposure
 * solve; unchecked = held out with an identity gain, as the
 * holdout), "Optimize vignetting" maps `optimize.vignetting`, and "Camera
 * response curve" maps the lens-group curve selection (Automatic unless an
 * explicit curve is assigned). The explanatory sentence under the
 * brightness dropdown renders as an ⓘ tooltip.
 */

const EXPOSURE_FRAME = { x: 180, y: 120, width: 560, height: 380 };

export function ExposureSettingsDialog(props: {
  project: PanobellaProjectV1;
  onClose: () => void;
}) {
  const tr = useTr();
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const [draft, setDraft] = React.useState<PhotometricSettingsV1>(() => ({
    ...props.project.photometric,
  }));
  const [optimizeDraft, setOptimizeDraft] = React.useState<ProjectOptimizeV1>(() => ({
    ...(props.project.optimize ?? ({} as ProjectOptimizeV1)),
    vignetting: props.project.optimize?.vignetting ?? "auto",
  }));
  // The checklist reads the DRAFT (not the stored project) so toggles apply
  // on OK — `excluded` holds the ids currently held out of the solve.
  const excluded = React.useMemo(
    () => new Set(draft.excluded_images ?? []),
    [draft.excluded_images],
  );

  const brightness =
    draft.exposure_comp === "strong"
      ? "always"
      : draft.exposure_comp === "off"
        ? "off"
        : "if_necessary";
  const whiteBalance = draft.exposure_mode === "rgb" ? "rgb" : "scalar";
  const vignetting = optimizeDraft.vignetting ?? "auto";
  const lensGroupId = props.project.lens_groups[0]?.id ?? null;
  const curveSelection = lensGroupId
    ? (props.project.lens_group_response_curves?.[lensGroupId] ?? null)
    : null;
  const storedCurve = props.project.response_curves?.[0] ?? null;
  const curveMode =
    curveSelection === "linear"
      ? "linear"
      : curveSelection && curveSelection !== "auto"
        ? "explicit"
        : "auto";

  /** Applies the first lens group's curve selection immediately (the same
   * command the Exposure panel's icons drive). "Stored curve" assigns the
   * first stored asset. */
  const applyCurveSelection = async (mode: string) => {
    if (!lensGroupId) return;
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_lens_group_response_curve", {
        lens_group_id: lensGroupId,
        selection_mode: mode,
        asset_id: mode === "explicit" ? (storedCurve?.id ?? null) : null,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const ok = async () => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
        settings: draft,
      });
      applyProjectState(state);
      const optimized = await appInvoke<ProjectStateResponse>("project_set_optimize", {
        settings: optimizeDraft,
      });
      applyProjectState(optimized);
      props.onClose();
    } catch (error) {
      setError(String(error));
    }
  };

  const frame: PtWindowProps["frame"] = { ...EXPOSURE_FRAME, z: 70, open: true };

  return (
    <PtWindow
      id="exposure_settings"
      title={tr("Exposure and color adjustment settings")}
      frame={frame}
      topZ={70}
      onFocus={() => {}}
      onClose={props.onClose}
      onMove={() => {}}
      onResize={() => {}}
    >
      <div className="pt-expset" data-testid="exposure-settings-dialog">
        <div className="pt-expset-section">{tr("Per image:")}</div>
        <div className="pt-expset-columns">
          <div className="pt-expset-main">
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Optimize brightness:")}</span>
              <PtDropdown
                value={brightness}
                options={[
                  { value: "off", label: tr("Disabled") },
                  { value: "if_necessary", label: tr("Only if necessary") },
                  { value: "always", label: tr("Always") },
                ]}
                onChange={(value) =>
                  setDraft((current) => ({
                    ...current,
                    exposure_comp: value === "always" ? "strong" : value === "off" ? "off" : "on",
                  }))
                }
                title={tr(
                  "Brighter/darker images are balanced automatically. 'Only if necessary' leaves well-exposed images untouched; the exposure time of your images is known and brightness will not be re-exposed.",
                )}
              />
            </div>
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Optimize white balance:")}</span>
              <PtDropdown
                value={whiteBalance}
                options={[
                  { value: "scalar", label: tr("Disabled") },
                  { value: "rgb", label: tr("Per channel") },
                ]}
                onChange={(value) => setDraft((current) => ({ ...current, exposure_mode: value }))}
                title={tr(
                  "Per-channel gain optimization corrects color casts between images (the engine's rgb exposure mode).",
                )}
              />
            </div>
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Optimize lens flare:")}</span>
              <PtDropdown
                value="disabled"
                disabled
                title={tr("The engine has no lens flare model yet, so this control is disabled.")}
                options={[{ value: "disabled", label: tr("Disabled") }]}
                onChange={() => {}}
              />
            </div>
          </div>
          <div className="pt-expset-images">
            <div className="pt-field-label">{tr("Images:")}</div>
            <div className="pt-expset-image-list" role="list">
              {props.project.images.map((image, index) => {
                const participate = image.enabled && !excluded.has(image.id);
                return (
                  <div key={image.id} className="pt-expset-image-row" role="listitem">
                    <span>{index + 1}</span>
                    <input
                      type="checkbox"
                      checked={participate}
                      disabled={!image.enabled}
                      aria-label={tr("Optimize exposure of image {n}", { n: index + 1 })}
                      title={
                        image.enabled
                          ? tr(
                              "Checked: this image participates in the exposure solve. Uncheck to hold it out — it keeps an identity exposure gain (global white balance and any explicit per-image gain still apply) and cannot influence the other images' solved gains.",
                            )
                          : tr("Disabled images do not participate in the exposure solve.")
                      }
                      onChange={(event) => {
                        const next = new Set(excluded);
                        if (event.target.checked) {
                          next.delete(image.id);
                        } else {
                          next.add(image.id);
                        }
                        setDraft((current) => ({
                          ...current,
                          excluded_images:
                            next.size > 0
                              ? (Array.from(next) as number[]).sort((x, y) => x - y)
                              : null,
                        }));
                      }}
                    />
                  </div>
                );
              })}
            </div>
          </div>
        </div>

        <div className="pt-expset-section">{tr("Global:")}</div>
        <div className="pt-expset-row">
          <span className="pt-expset-label">{tr("Optimize vignetting:")}</span>
          <PtDropdown
            value={vignetting === "auto" || vignetting === "off" ? vignetting : "enabled"}
            options={[
              { value: "auto", label: tr("Automatic") },
              { value: "off", label: tr("Disabled") },
              { value: "enabled", label: tr("Enabled") },
            ]}
            onChange={(value) =>
              setOptimizeDraft((current) => ({
                ...current,
                vignetting: value === "enabled" ? "estimate" : value === "auto" ? "auto" : "off",
              }))
            }
            title={tr("Estimates and corrects lens vignetting per lens group during the solve.")}
          />
        </div>
        <div className="pt-expset-row">
          <span className="pt-expset-label">{tr("Camera response curve:")}</span>
          <PtDropdown
            value={curveMode}
            options={[
              { value: "auto", label: tr("Automatic") },
              { value: "linear", label: tr("Linear") },
              ...(storedCurve ? [{ value: "explicit", label: tr("Stored curve") }] : []),
            ]}
            disabled={!lensGroupId}
            title={
              lensGroupId
                ? tr(
                    "Assigns the first lens group's camera response curve: Automatic estimates per bracket set, Linear skips the curve, Stored curve uses the asset estimated/stored from the Exposure panel.",
                  )
                : tr("No lens group in this project — the curve selection needs a lens group.")
            }
            onChange={(value) => void applyCurveSelection(value)}
          />
        </div>

        <div className="pt-expset-buttons">
          <PtButton
            title={tr("Restores the default exposure and color adjustment settings")}
            onClick={() => {
              setDraft((current) => ({
                ...current,
                exposure_comp: "on",
                exposure_mode: "scalar",
                wb_kelvin: 0,
                wb_tint: 0,
                exposure_reference_id: null,
                excluded_images: null,
                vignetting_strength: 1,
              }));
              setOptimizeDraft((current) => ({ ...current, vignetting: "auto" }));
            }}
          >
            {tr("Defaults")}
          </PtButton>
          <PtButton variant="default" onClick={() => void ok()}>
            {tr("OK")}
          </PtButton>
          <PtButton onClick={props.onClose}>{tr("Cancel")}</PtButton>
        </div>
      </div>
    </PtWindow>
  );
}
