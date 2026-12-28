import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import type { ImageViewpointMode, ProjectOptimizeV1 } from "../../app/types/editor";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";

/**
 * Optimizer panel (simple and advanced modes).
 *
 * Controls map onto `ProjectOptimizeV1` (persisted through
 * `project_set_optimize`) and run the solve through `optimizer_run` — the
 * thin wrapper over the align solve+persist stage (no detection,
 * stored control points only):
 * - "Anchor image:" stepper → `fixed_images` (single anchor).
 * - "Optimize lens focal length:" → `optimize_lens` (+ per-group
 *   `self_calib = "focal"` while checked).
 * - "Minimize lens distortion:" None/Light/Heavy/"Heavy + lens shift" →
 *   `optimize_distortion` / `optimize_principal_point` / `optimize_shift`
 *   (see `distortionPreset`).
 * - Advanced "Optimize globally:" matrix: FoV/Focal Length + a/b/c + shifts
 *   bind the same fields (a/b/c move together — the engine has one
 *   distortion switch); Fisheye factor and Shear (horz/vert) have no engine
 *   counterpart and ship disabled with tooltips.
 * - "Optimize per image:" Yaw/Pitch/Roll matrix + "Use control points of:"
 *   checklist both express `excluded_images` (unchecking holds the image's
 *   pose; its CPs still constrain the other images). The engine optimizes
 *   all pose parameters together, so the three checkboxes move as one. The
 *   per-image Viewpoint dropdown binds
 *   `viewpoint_modes` (Reset zeroes that image's viewpoint translation on
 *   the next optimize; Keep freezes it; Optimize solves for it).
 * - "Level in second pass" binds `level_second_pass`:
 *   the second pass solves the horizon from the hor/vert line constraints
 *   (`straighten_constraints`) and bakes the shared world rotation into the
 *   solved poses. "Link roll" / "Link pitch" ship disabled (no solver input).
 */

/** "Minimize lens distortion" presets → ProjectOptimizeV1 flags. */
export function distortionPreset(optimize: ProjectOptimizeV1): string {
  if (!optimize.optimize_distortion) return "none";
  if (optimize.optimize_shift) return "heavy_shift";
  if (optimize.optimize_principal_point) return "heavy";
  return "light";
}

export function applyDistortionPreset(
  optimize: ProjectOptimizeV1,
  preset: string,
): ProjectOptimizeV1 {
  return {
    ...optimize,
    optimize_distortion: preset !== "none",
    optimize_principal_point: preset === "heavy" || preset === "heavy_shift",
    optimize_shift: preset === "heavy_shift",
  };
}

function anchorOf(optimize: ProjectOptimizeV1 | null): number {
  const first = optimize?.fixed_images?.[0];
  return typeof first === "number" ? first : 0;
}

/** Per-image viewpoint mode (default "optimize"). */
export function viewpointModeOf(
  optimize: ProjectOptimizeV1 | null,
  imageId: number,
): ImageViewpointMode {
  return optimize?.viewpoint_modes?.[String(imageId)] ?? "optimize";
}

/** What a project without optimizer settings uses. */
export const DEFAULT_OPTIMIZE: ProjectOptimizeV1 = {
  lens_grouping: "exif",
  focal_bin_mm: 0,
  optimize_poses: true,
  fixed_images: [],
  optimize_lens: true,
  optimize_distortion: true,
  optimize_principal_point: false,
  optimize_shift: true,
  optimize_viewpoint: false,
  viewpoint_plane_axis: "z",
  robust_loss: "huber",
  self_calib: "off",
  self_calib_iters: 5,
  optimize_rolling_shutter: false,
  rolling_shutter_default: null,
  vignetting: "off",
  vignetting_terms: 2,
  vignetting_lambda: 0.5,
  ca: "off",
  ca_model: "scale",
  excluded_images: null,
  level_second_pass: false,
  viewpoint_modes: null,
};

export function OptimizerPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const [advanced, setAdvanced] = React.useState(false);
  const [running, setRunning] = React.useState(false);
  // The run stays "running" until the queued job reaches a terminal state —
  // optimizer_run resolves with the job id at queue time, so a `finally`
  // re-enable here would allow queueing duplicate solves.
  const runningJobIdRef = React.useRef<string | null>(null);
  const jobs = useAppStore((store) => store.jobs);
  React.useEffect(() => {
    const jobId = runningJobIdRef.current;
    if (!jobId) return;
    const job = jobs.find((candidate) => candidate.id === jobId);
    if (job && ["succeeded", "failed", "canceled"].includes(job.status)) {
      runningJobIdRef.current = null;
      setRunning(false);
    }
  }, [jobs]);

  const project = projectState?.project ?? null;
  const images = project?.images ?? [];
  const optimize: ProjectOptimizeV1 = project?.optimize ?? DEFAULT_OPTIMIZE;
  const anchor = anchorOf(project?.optimize ?? null);
  const excluded = new Set(project?.optimize?.excluded_images ?? []);

  if (!project || images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const persist = async (next: ProjectOptimizeV1) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_optimize", {
        settings: next,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const patch = (update: (current: ProjectOptimizeV1) => ProjectOptimizeV1) => {
    void persist(update({ ...optimize, fixed_images: [...optimize.fixed_images] }));
  };

  const runOptimizer = async (initialize: boolean) => {
    setError(null);
    setRunning(true);
    try {
      const jobId = await appInvoke<string>("optimizer_run", { initialize });
      runningJobIdRef.current = jobId;
      // Progress + the persisted solution arrive through the job events
      // (which refresh the project state on completion).
    } catch (error) {
      setError(String(error));
      setRunning(false);
    }
  };

  const unbackedTooltip = tr("The solver has no input for this parameter, so it stays disabled.");
  const levelSecondPassTooltip = tr(
    "After the main solve, level the horizon from the horizontal/vertical line constraints and bake the shared world rotation into the solved poses. Requires hor/vert line constraints (straighten) to have an effect.",
  );
  const viewpointModeTooltip = tr(
    "Optimize solves this image's viewpoint translation; Keep keeps its current value without further optimization; Reset zeroes it on the next optimize. Applies to images with viewpoint correction enabled.",
  );
  const poseRowTooltip = tr(
    "The engine optimizes all pose parameters together: unchecking any box holds the image's pose (excluded from optimization); its control points still constrain the other images.",
  );

  const isExcluded = (id: number) => excluded.has(id);
  const toggleExcluded = (id: number) => {
    const next = new Set(excluded);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    patch((current) => ({
      ...current,
      excluded_images: next.size > 0 ? Array.from(next).sort((a, b) => a - b) : null,
    }));
  };

  const setViewpointMode = (id: number, mode: ImageViewpointMode) => {
    patch((current) => {
      const next: Record<string, ImageViewpointMode> = {
        ...(current.viewpoint_modes ?? {}),
      };
      // Only non-default modes are persisted (schema stays lean, matching
      // excluded_images); back to "optimize" drops the entry.
      if (mode === "optimize") delete next[String(id)];
      else next[String(id)] = mode;
      return {
        ...current,
        viewpoint_modes: Object.keys(next).length > 0 ? next : null,
      };
    });
  };

  const renderPerImageMatrix = () => (
    <table className="pt-opt-matrix" data-testid="opt-per-image">
      <thead>
        <tr>
          <th />
          <th>{tr("Yaw")}</th>
          <th>{tr("Pitch")}</th>
          <th>{tr("Roll")}</th>
          <th>{tr("Viewpoint")}</th>
        </tr>
      </thead>
      <tbody>
        {images.map((image, index) => {
          const isAnchor = image.id === anchor;
          const optimized = !isExcluded(image.id) && !isAnchor;
          return (
            <tr key={image.id} data-testid={`opt-row-${image.id}`}>
              <td className="pt-opt-row-label">{index + 1}</td>
              {["yaw", "pitch", "roll"].map((axis) => (
                <td key={axis}>
                  <input
                    type="checkbox"
                    checked={optimized}
                    disabled={isAnchor}
                    title={isAnchor ? tr("The anchor image's pose is held fixed.") : poseRowTooltip}
                    aria-label={tr("Optimize {axis} of image {n}", { axis, n: index + 1 })}
                    onChange={() => toggleExcluded(image.id)}
                  />
                </td>
              ))}
              <td>
                <PtDropdown
                  value={viewpointModeOf(optimize, image.id)}
                  options={[
                    { value: "optimize", label: tr("Optimize") },
                    { value: "keep", label: tr("Keep") },
                    { value: "reset", label: tr("Reset") },
                  ]}
                  onChange={(value) => setViewpointMode(image.id, value as ImageViewpointMode)}
                  title={viewpointModeTooltip}
                  ariaLabel={tr("Viewpoint of image {n}", { n: index + 1 })}
                />
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );

  return (
    <div className="pt-opt" data-testid="optimizer-panel">
      {advanced ? (
        <>
          <PtButton onClick={() => setAdvanced(false)} title={tr("Switch to the simple controls")}>
            ◀ {tr("Simple")}
          </PtButton>

          {/* The per-image matrix at the left, the "Use control
              points of:" checklist docked at the right edge (a plain stack
              pushes it below the fold once the image count grows). */}
          <div className="pt-opt-advanced">
            <div className="pt-opt-advanced-main">
              <div className="pt-opt-section">{tr("Optimize globally:")}</div>
              <table className="pt-opt-matrix" data-testid="opt-global-matrix">
                <thead>
                  <tr>
                    <th />
                    <th>{tr("FoV / Focal Length")}</th>
                    <th>a</th>
                    <th>b</th>
                    <th>c</th>
                    <th>{tr("Fisheye factor")}</th>
                    <th>{tr("Shift (long side)")}</th>
                    <th>{tr("Shift (short side)")}</th>
                    <th>{tr("Shear (horz)")}</th>
                    <th>{tr("Shear (vert)")}</th>
                  </tr>
                </thead>
                <tbody>
                  <tr>
                    <td className="pt-opt-row-label">{tr("Global lens profile")}</td>
                    <td>
                      <input
                        type="checkbox"
                        data-testid="opt-global-lens"
                        checked={optimize.optimize_lens}
                        title={tr("Optimizes the lens focal length (per lens group).")}
                        onChange={(event) =>
                          patch((current) => ({
                            ...current,
                            optimize_lens: event.target.checked,
                            self_calib: event.target.checked ? "focal" : "off",
                          }))
                        }
                      />
                    </td>
                    {["a", "b", "c"].map((axis) => (
                      <td key={axis}>
                        <input
                          type="checkbox"
                          data-testid={`opt-global-dist-${axis}`}
                          checked={optimize.optimize_distortion}
                          title={tr(
                            "The engine has one distortion model: a, b and c are optimized together.",
                          )}
                          onChange={(event) =>
                            patch((current) => ({
                              ...current,
                              optimize_distortion: event.target.checked,
                            }))
                          }
                        />
                      </td>
                    ))}
                    <td>
                      <input
                        type="checkbox"
                        disabled
                        title={unbackedTooltip}
                        aria-label={tr("Fisheye factor")}
                      />
                    </td>
                    <td>
                      <input
                        type="checkbox"
                        data-testid="opt-global-shift"
                        checked={optimize.optimize_shift}
                        title={tr(
                          "The engine has one lens-shift model: long/short side shifts are optimized together.",
                        )}
                        onChange={(event) =>
                          patch((current) => ({ ...current, optimize_shift: event.target.checked }))
                        }
                      />
                    </td>
                    <td>
                      <input
                        type="checkbox"
                        data-testid="opt-global-shift-short"
                        checked={optimize.optimize_shift}
                        title={tr(
                          "The engine has one lens-shift model: long/short side shifts are optimized together.",
                        )}
                        onChange={(event) =>
                          patch((current) => ({ ...current, optimize_shift: event.target.checked }))
                        }
                      />
                    </td>
                    <td>
                      <input
                        type="checkbox"
                        disabled
                        title={unbackedTooltip}
                        aria-label={tr("Shear (horz)")}
                      />
                    </td>
                    <td>
                      <input
                        type="checkbox"
                        disabled
                        title={unbackedTooltip}
                        aria-label={tr("Shear (vert)")}
                      />
                    </td>
                  </tr>
                </tbody>
              </table>

              <div className="pt-opt-section">{tr("Optimize per image:")}</div>
              {renderPerImageMatrix()}

              <div className="pt-opt-bottom">
                <span className="pt-lens-label">{tr("Hor / vert control points:")}</span>
                <PtDropdown
                  value={optimize.level_second_pass ? "level_second" : "none"}
                  options={[
                    { value: "none", label: tr("Not used") },
                    { value: "level_second", label: tr("Level in second pass") },
                  ]}
                  onChange={(value) =>
                    patch((current) => ({
                      ...current,
                      level_second_pass: value === "level_second",
                    }))
                  }
                  title={levelSecondPassTooltip}
                  ariaLabel={tr("Hor / vert control points:")}
                />
                <PtCheckbox
                  label={tr("Link roll")}
                  checked={false}
                  disabled
                  onChange={() => {}}
                  title={unbackedTooltip}
                />
                <PtCheckbox
                  label={tr("Link pitch")}
                  checked={false}
                  disabled
                  onChange={() => {}}
                  title={unbackedTooltip}
                />
              </div>
              <div className="pt-opt-run">
                <PtButton
                  variant="default"
                  disabled={running}
                  onClick={() => void runOptimizer(false)}
                >
                  {running ? tr("Optimizing…") : tr("Run Optimizer")}
                </PtButton>
              </div>
            </div>
            <div className="pt-opt-use-cp" data-testid="opt-use-cp">
              <div className="pt-field-label">{tr("Use control points of:")}</div>
              <div className="pt-opt-use-cp-list">
                {images.map((image, index) => (
                  <label key={image.id} className="pt-checkbox-row">
                    <input
                      type="checkbox"
                      checked={!isExcluded(image.id)}
                      disabled={image.id === anchor}
                      title={
                        image.id === anchor
                          ? tr("The anchor image's pose is held fixed.")
                          : tr(
                              "Unchecked holds the image's pose during the solve (its control points still constrain the other images).",
                            )
                      }
                      onChange={() => toggleExcluded(image.id)}
                      data-testid={`opt-use-cp-${image.id}`}
                    />
                    <span>{index + 1}</span>
                  </label>
                ))}
              </div>
            </div>
          </div>
        </>
      ) : (
        <>
          <PtButton onClick={() => setAdvanced(true)} title={tr("Switch to the per-image matrix")}>
            {tr("Advanced")} ▶
          </PtButton>

          <div className="pt-opt-row">
            <span className="pt-lens-label">{tr("Anchor image:")}</span>
            <PtNumberField
              value={anchor + 1}
              min={1}
              max={images.length}
              onCommit={(value) =>
                patch((current) => ({
                  ...current,
                  fixed_images: [Math.min(Math.max(1, value) - 1, images.length - 1)],
                }))
              }
            />
          </div>
          <div className="pt-opt-row">
            <span className="pt-lens-label">{tr("Optimize lens focal length:")}</span>
            <input
              type="checkbox"
              data-testid="opt-focal"
              checked={optimize.optimize_lens}
              title={tr(
                "Optimizes the lens focal length (per lens group self-calibration while checked).",
              )}
              onChange={(event) =>
                patch((current) => ({
                  ...current,
                  optimize_lens: event.target.checked,
                  self_calib: event.target.checked ? "focal" : "off",
                }))
              }
            />
          </div>
          <div className="pt-opt-row">
            <span className="pt-lens-label">{tr("Minimize lens distortion:")}</span>
            <PtDropdown
              value={distortionPreset(optimize)}
              options={[
                { value: "none", label: tr("None") },
                { value: "light", label: tr("Light") },
                { value: "heavy", label: tr("Heavy") },
                { value: "heavy_shift", label: tr("Heavy + lens shift") },
              ]}
              onChange={(value) => patch((current) => applyDistortionPreset(current, value))}
              title={tr(
                "None: off · Light: distortion · Heavy: distortion + principal point · Heavy + lens shift: distortion + principal point + shift.",
              )}
            />
          </div>
          <div className="pt-opt-run">
            <PtButton variant="default" disabled={running} onClick={() => void runOptimizer(false)}>
              {running ? tr("Optimizing…") : tr("Run Optimizer")}
            </PtButton>
          </div>
        </>
      )}

      <div className="pt-opt-status" data-testid="opt-status">
        {project.camera_solution
          ? tr("Mean reprojection error: {error} px", {
              error: (project.camera_solution.mean_reprojection_error_px ?? 0).toFixed(2),
            })
          : tr("No solution yet — run the optimizer or align the project.")}
        <button type="button" className="pt-link" onClick={() => void runOptimizer(true)}>
          {tr("Initialize and Optimize")}
        </button>
      </div>
    </div>
  );
}
