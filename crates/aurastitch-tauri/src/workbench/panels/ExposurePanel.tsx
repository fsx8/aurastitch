import React from "react";
import { useAppStore } from "../../app/store";
import type {
  AuraProjectV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
  ProjectStateResponse,
  ResponseCurveAssetV1,
} from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke, appPreviewImage, revokePreviewUrl } from "../../runtime";
import { ExposureSettingsDialog } from "../dialogs/ExposureSettingsDialog";
import { PencilIcon, ToolbarOpenIcon, ToolbarSaveIcon, TrashIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtDisclosure } from "../widgets/PtDisclosure";

/** The old photometric content (HDR/seam/blend/RAW sections) rehosts as the
 * panel's "AuraStitch extras" — it carries the exposure
 * front page; the engine extras keep their existing draft/save container
 * (§3.1 anchoring: extras pinned to the bottom, visually quieter). */
const PhotometricTabContainer = React.lazy(async () => ({
  default: (await import("./exposure/PhotometricTabContainer")).PhotometricTabContainer,
}));

/**
 * Exposure panel: "Automatic exposure and color
 * adjustment" with Optimize now! / Settings… / Reset, the vignetting-curve
 * plot (backend-rendered via `vignetting_get_preview`) and the camera
 * response-curve plot (drawn from the project's stored curve asset) — black
 * grid, yellow curves.
 *
 * Mapping: "Optimize now!" re-runs the optimizer (exposure
 * and color are part of the solve); "Reset" restores the default exposure
 * settings; the response-curve icon row wires the real commands (estimate,
 * reset-to-auto) and ships the unbacked icons disabled with tooltips. The
 * flare control (in the settings dialog) has no engine model anywhere.
 */

export const DEFAULT_PHOTOMETRIC_EXPOSURE: Pick<
  PhotometricSettingsV1,
  | "exposure_comp"
  | "exposure_mode"
  | "wb_kelvin"
  | "wb_tint"
  | "exposure_reference_id"
  | "vignetting_strength"
> = {
  exposure_comp: "on",
  exposure_mode: "scalar",
  wb_kelvin: 0,
  wb_tint: 0,
  exposure_reference_id: null,
  vignetting_strength: 1,
};

/** First stored response curve asset of the project, if any. */
export function firstResponseCurve(project: AuraProjectV1): ResponseCurveAssetV1 | null {
  return project.response_curves?.[0] ?? null;
}

/** Dark grid + accent curve plot. Pure SVG, deterministic. */
export function CurvePlot(props: {
  /** Curve samples in [0,1]; linear identity when omitted. */
  samples?: number[] | null;
  width: number;
  height: number;
  label: string;
}) {
  const w = props.width;
  const h = props.height;
  const cols = 8;
  const rows = 5;
  const samples = props.samples && props.samples.length >= 2 ? props.samples : null;
  const points = samples
    ? samples
        .map((value, index) => {
          const x = (index / (samples!.length - 1)) * w;
          const y = h - Math.min(1, Math.max(0, value)) * h;
          return `${x.toFixed(2)},${y.toFixed(2)}`;
        })
        .join(" ")
    : null;
  return (
    <figure className="pt-exposure-plot" data-testid={props.label} aria-label={props.label}>
      <svg
        width={w}
        height={h}
        viewBox={`0 0 ${w} ${h}`}
        role="img"
        aria-label={props.label}
        data-curve={points ? "stored" : "empty"}
      >
        <rect width={w} height={h} fill="var(--pt-canvas-bg)" />
        {Array.from({ length: cols + 1 }, (_, i) => (
          <line
            key={`v${i}`}
            x1={(i * w) / cols}
            y1={0}
            x2={(i * w) / cols}
            y2={h}
            stroke="var(--pt-separator)"
            strokeWidth={1}
          />
        ))}
        {Array.from({ length: rows + 1 }, (_, i) => (
          <line
            key={`h${i}`}
            x1={0}
            y1={(i * h) / rows}
            x2={w}
            y2={(i * h) / rows}
            stroke="var(--pt-separator)"
            strokeWidth={1}
          />
        ))}
        {points ? (
          <polyline points={points} fill="none" stroke="var(--pt-active-mark)" strokeWidth={1.5} />
        ) : (
          <line
            x1={0}
            y1={h}
            x2={w}
            y2={0}
            stroke="var(--pt-fg-dim)"
            strokeWidth={1}
            strokeDasharray="3 3"
          />
        )}
      </svg>
    </figure>
  );
}

export function ExposurePanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  // Simple mode hides the engine-extras photometric sections (the old
  // workspace's advanced gating, now scoped to the rehosted extras).
  const uiMode = useAppStore(
    (store) => store.prefsDraft?.ui_mode ?? store.projectState?.preferences.ui_mode ?? "simple",
  );
  const [settingsOpen, setSettingsOpen] = React.useState(false);
  const [running, setRunning] = React.useState(false);
  const [vignetteUrl, setVignetteUrl] = React.useState<string | null>(null);
  const [extrasOpen, setExtrasOpen] = React.useState(false);
  // Same lifecycle as the Optimizer panel: running until the queued job is
  // terminal (optimizer_run resolves at queue time).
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
  const lensGroupId = project?.lens_groups?.[0]?.id ?? null;
  const curve = project ? firstResponseCurve(project) : null;

  // Backend-rendered vignetting preview (`vignetting_get_preview`).
  React.useEffect(() => {
    if (!lensGroupId) {
      setVignetteUrl(null);
      return;
    }
    let cancelled = false;
    let url: string | null = null;
    appPreviewImage("vignetting_get_preview", { lens_group_id: lensGroupId })
      .then((res) => {
        if (cancelled) {
          revokePreviewUrl(res.url);
          return;
        }
        url = res.url;
        setVignetteUrl(res.url);
      })
      .catch(() => {
        if (!cancelled) setVignetteUrl(null);
      });
    return () => {
      cancelled = true;
      if (url) revokePreviewUrl(url);
    };
  }, [lensGroupId]);

  if (!project || project.images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const photometric: PhotometricSettingsV1 = project.photometric;
  const optimize: ProjectOptimizeV1 = project.optimize ?? {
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
  };

  const persistPhotometric = async (patch: Partial<PhotometricSettingsV1>) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
        settings: { ...photometric, ...patch },
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const optimizeNow = async () => {
    setError(null);
    setRunning(true);
    try {
      // The solver optimizes exposure/color together with the geometry.
      const jobId = await appInvoke<string>("optimizer_run", { initialize: false });
      runningJobIdRef.current = jobId;
    } catch (error) {
      setError(String(error));
      setRunning(false);
    }
  };

  const resetExposure = async () => {
    await persistPhotometric(DEFAULT_PHOTOMETRIC_EXPOSURE);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_optimize", {
        settings: { ...optimize, vignetting: "off" },
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const estimateCurve = async () => {
    const bracket = project.images.find((image) => image.bracket_id)?.bracket_id;
    if (!bracket) return;
    setError(null);
    try {
      // Estimate from the bracket set, store the resulting asset (the plot
      // reads stored assets), then assign it to the first lens group.
      const estimate = await appInvoke<{
        estimate: { asset: ResponseCurveAssetV1 };
      }>("project_estimate_response_curve", { bracket_id: bracket });
      const stored = await appInvoke<ProjectStateResponse>("project_store_response_curve_asset", {
        asset: estimate.estimate.asset,
      });
      applyProjectState(stored);
      if (lensGroupId) {
        const assigned = await appInvoke<ProjectStateResponse>(
          "project_set_lens_group_response_curve",
          {
            lens_group_id: lensGroupId,
            selection_mode: "explicit",
            asset_id: estimate.estimate.asset.id,
          },
        );
        applyProjectState(assigned);
      }
    } catch (error) {
      setError(String(error));
    }
  };

  const unbackedTooltip = tr("This action has no engine support yet and is therefore disabled.");

  return (
    <div className="pt-exposure" data-testid="exposure-panel">
      <div className="pt-section-header">
        <h2>{tr("Automatic exposure and color adjustment")}</h2>
      </div>
      <div className="pt-exposure-actions">
        <PtButton variant="default" disabled={running} onClick={() => void optimizeNow()}>
          {running ? tr("Optimizing…") : tr("Optimize now!")}
        </PtButton>
        <PtButton onClick={() => setSettingsOpen(true)}>{tr("Settings…")}</PtButton>
        <PtButton
          title={tr("Restores the default exposure and color settings")}
          onClick={() => void resetExposure()}
        >
          {tr("Reset")}
        </PtButton>
      </div>

      <div className="pt-exposure-plots">
        <div className="pt-exposure-plot-group">
          <div className="pt-field-label">{tr("Vignetting curve:")}</div>
          <div className="pt-exposure-icons">
            <PtButton
              ariaLabel={tr("Import vignetting parameters")}
              disabled
              title={unbackedTooltip}
            >
              <ToolbarOpenIcon size={14} />
            </PtButton>
            <PtButton
              ariaLabel={tr("Export vignetting parameters")}
              disabled
              title={unbackedTooltip}
            >
              <ToolbarSaveIcon size={14} />
            </PtButton>
          </div>
          {vignetteUrl ? (
            <img
              className="pt-exposure-plot-img"
              src={vignetteUrl}
              alt={tr("Vignetting curve")}
              data-testid="vignetting-plot"
            />
          ) : (
            <CurvePlot samples={null} width={240} height={160} label={tr("Vignetting curve")} />
          )}
        </div>
        <div className="pt-exposure-plot-group">
          <div className="pt-field-label">{tr("Camera response curve:")}</div>
          <div className="pt-exposure-icons">
            <PtButton
              ariaLabel={tr("Estimate response curve")}
              title={
                project.images.some((image) => image.bracket_id)
                  ? tr("Estimates the camera response curve from the bracketed images.")
                  : tr("Requires bracketed images (no bracket sets in this project).")
              }
              disabled={!project.images.some((image) => image.bracket_id)}
              onClick={() => void estimateCurve()}
            >
              +
            </PtButton>
            <PtButton
              ariaLabel={tr("Remove response curve assignment")}
              title={curve ? tr("Resets the camera response curve to Automatic.") : unbackedTooltip}
              disabled={!curve}
              onClick={() => {
                const groupId = lensGroupId;
                if (!groupId) return;
                void appInvoke<ProjectStateResponse>("project_set_lens_group_response_curve", {
                  lens_group_id: groupId,
                  selection_mode: "auto",
                })
                  .then(applyProjectState)
                  .catch((error) => setError(String(error)));
              }}
            >
              <TrashIcon size={14} />
            </PtButton>
            <PtButton ariaLabel={tr("Open response curve file")} disabled title={unbackedTooltip}>
              <ToolbarOpenIcon size={14} />
            </PtButton>
            <PtButton
              ariaLabel={tr("Save response curve asset")}
              disabled
              title={unbackedTooltip}
              onClick={() => {}}
            >
              <ToolbarSaveIcon size={14} />
            </PtButton>
            <PtButton
              ariaLabel={tr("Edit response curve")}
              disabled
              title={tr("Per-image curve assignment lives in the Image Parameters table (E3).")}
            >
              <PencilIcon size={14} />
            </PtButton>
          </div>
          <CurvePlot
            samples={curve && curve.channels.channels === "mono" ? curve.channels.samples : null}
            width={240}
            height={160}
            label={tr("Camera response curve")}
          />
        </div>
      </div>

      {settingsOpen ? (
        <ExposureSettingsDialog project={project} onClose={() => setSettingsOpen(false)} />
      ) : null}

      {uiMode === "advanced" ? (
        <PtDisclosure
          className="pt-exposure-extras"
          label={tr("AuraStitch extras")}
          open={extrasOpen}
          onToggle={setExtrasOpen}
        >
          <React.Suspense fallback={null}>
            <PhotometricTabContainer embedded hideTitle />
          </React.Suspense>
        </PtDisclosure>
      ) : null}
    </div>
  );
}
