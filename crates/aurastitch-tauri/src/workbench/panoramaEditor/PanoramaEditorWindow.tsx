/**
 * Panorama Editor window content:
 * toolbar (select/pan/target, straighten trio, crop pair, zoom, eye,
 * display-mode trio, grid/layers/info) plus the quieter AuraStitch tool
 * group (mask brush, annotations), the live canvas, and the 6 collapsible
 * sidebar sections. Interactions: view-local
 * pan/zoom/roll/recenter never write project state; straighten/crop/FoV/
 * projection/pose commits go through the existing editor IPC (undoable).
 */

import React from "react";
import { useAppStore } from "../../app/store";
import type {
  CpListEntry,
  CpListResponse,
  PhotometricSettingsV1,
  ProjectStateResponse,
} from "../../app/types";
import { k, useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { pathBaseName } from "../../lib/paths";
import { appInvoke, appPreviewImage, revokePreviewUrl } from "../../runtime";
import {
  type PtIconProps,
  ToolbarOpenExternalIcon,
  ToolbarPanoramaEditorIcon,
  ToolbarRerunPlayIcon,
  ToolbarViewListIcon,
  ToolbarViewThumbsIcon,
  ToolbarZoomInIcon,
  ToolbarZoomOutIcon,
  InfoDotIcon,
  SidebarControlPointsIcon,
  SidebarCropIcon,
} from "../icons";
import type { RenderStats } from "../renderer/core/Renderer";
import type { DisplayMode } from "../renderer/core/Scene";
import type { RenderExtras } from "../renderer/interop";
import type { PeEngine, PeSettledState, PeTool } from "../renderer/PeEngine";
import type { OverlayData } from "../renderer/PeOverlays";
import {
  PtToolbar,
  PtToolbarButton,
  PtToolbarSeparator,
  PtToolbarSpacer,
} from "../widgets/PtToolbar";
import { AnnotationsPopover } from "./PeAnnotationsPopover";
import { PeCanvas } from "./PeCanvas";
import { PeSections, type PeSectionId, type PeSeamToolState } from "./PeSections";
import { getPreviewRenderStatus, subscribePreviewRenderStatus } from "./previewRenderStatus";
import { evaluateSeamToolGuard, seamStrokePayload } from "./seam/seamTool";
import type { SeamStroke } from "./seam/seamTool";

function SelectGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M5 3l10 7-4.5 1L13 16l-2.5 1L8 12.5 5 15V3z" fill="currentColor" />
    </svg>
  );
}
function PanGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path
        d="M10 3v14M3 10h14M10 3l-2 2m2-2l2 2M10 17l-2-2m2 2l2-2M3 10l2-2m-2 2l2 2M17 10l-2-2m2 2l2 2"
        stroke="currentColor"
        strokeWidth="1.4"
      />
    </svg>
  );
}
function TargetGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <circle cx="10" cy="10" r="5.5" stroke="currentColor" strokeWidth="1.4" />
      <path d="M10 1v4M10 15v4M1 10h4M15 10h4" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}
function LevelGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M3 12l7-7 7 7" stroke="currentColor" strokeWidth="1.4" fill="none" />
      <path d="M3 16h14" stroke="currentColor" strokeWidth="1.4" />
    </svg>
  );
}
function RollGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M4 10a6 6 0 1 1 2 4.5" stroke="currentColor" strokeWidth="1.4" fill="none" />
      <path d="M5.2 17.2l.9-3.1 3.1.9" stroke="currentColor" strokeWidth="1.4" fill="none" />
    </svg>
  );
}
function GridGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M3 7h14M3 13h14M7 3v14M13 3v14" stroke="currentColor" strokeWidth="1.2" />
    </svg>
  );
}
function EyeGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M2 10s3-5 8-5 8 5 8 5-3 5-8 5-8-5-8-5z" stroke="currentColor" strokeWidth="1.4" />
      <circle cx="10" cy="10" r="2" fill="currentColor" />
    </svg>
  );
}
function SeamGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M6 3c2 4-2 6 0 7s-2 3 0 7" stroke="currentColor" strokeWidth="1.3" fill="none" />
      <path d="M3 3h5M3 17h5M13 3h4v14h-4" stroke="currentColor" strokeWidth="1.2" />
    </svg>
  );
}
function LayersGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path
        d="M10 3l7 4-7 4-7-4 7-4zM3 11l7 4 7-4"
        stroke="currentColor"
        strokeWidth="1.3"
        fill="none"
      />
    </svg>
  );
}
function MaskGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <rect
        x="3"
        y="3"
        width="14"
        height="14"
        stroke="currentColor"
        strokeWidth="1.3"
        fill="none"
      />
      <circle cx="10" cy="10" r="3" fill="currentColor" />
    </svg>
  );
}
function SeamEditGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M7 3c2 4-2 6 0 7s-2 3 0 7" stroke="currentColor" strokeWidth="1.3" fill="none" />
      <circle cx="13" cy="12" r="3.2" stroke="currentColor" strokeWidth="1.3" fill="none" />
      <circle cx="13" cy="12" r="1" fill="currentColor" />
    </svg>
  );
}
function SamplerGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path
        d="M16.2 3.8a2.2 2.2 0 0 0-3.1 0L9.6 7.3l3.1 3.1 3.5-3.5a2.2 2.2 0 0 0 0-3.1z"
        stroke="currentColor"
        strokeWidth="1.3"
      />
      <path
        d="M9 8.9L4.6 13.3a2.4 2.4 0 0 0-.6 1l-.7 2.4 2.4-.7a2.4 2.4 0 0 0 1-.6L11.1 11"
        stroke="currentColor"
        strokeWidth="1.3"
        fill="none"
      />
    </svg>
  );
}

const ZOOM_MAX = 8;
const ZOOM_MIN = 0.25;

/** `sample_pixel_color` response (Color sampler readout). */
type PixelSample = {
  rgb8: [number, number, number];
  rgb_f32: [number, number, number];
  u: number;
  v: number;
  x_base: number;
  y_base: number;
  preview_mode: string;
};

const PREVIEW_MODE_LABEL_KEYS: Record<string, string> = {
  display_referred: k("display-referred preview"),
  true_hdr: k("true HDR preview"),
};

/** The sampled color as a filled swatch. Drawn on a tiny canvas (not an
 * inline style) — the color only exists at readout time and the React UI
 * layer keeps DOM style mutation off-limits (refactor guardrails). */
function SamplerSwatch(props: { rgb8: [number, number, number] }) {
  const ref = React.useRef<HTMLCanvasElement | null>(null);
  React.useEffect(() => {
    const canvas = ref.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const [r, g, b] = props.rgb8;
    ctx.fillStyle = `rgb(${r}, ${g}, ${b})`;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }, [props.rgb8]);
  return (
    <canvas
      ref={ref}
      width={14}
      height={14}
      className="pe-sampler-swatch"
      aria-hidden="true"
      data-testid="pe-sampler-swatch"
    />
  );
}

export function PanoramaEditorWindow() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);

  const [tool, setTool] = React.useState<PeTool>("pan");
  const [displayMode, setDisplayMode] = React.useState<DisplayMode>("warped");
  const [exposureEv, setExposureEv] = React.useState(0);
  const [activeSection, setActiveSection] = React.useState<PeSectionId | null>(null);
  const [settled, setSettled] = React.useState<PeSettledState>({
    zoom: 1,
    draggingImageId: null,
    interacting: false,
  });
  const [capability, setCapability] = React.useState<{
    mode: "webgl2" | "compat";
    reason?: string;
  }>({
    mode: "webgl2",
  });
  const [extras, setExtras] = React.useState<RenderExtras | null>(null);
  const [hiddenImageIds, setHiddenImageIds] = React.useState<Set<number>>(new Set());
  const [layersOpen, setLayersOpen] = React.useState(false);
  const [infoOpen, setInfoOpen] = React.useState(false);
  const [infoStats, setInfoStats] = React.useState<RenderStats | null>(null);
  const [annotationsOpen, setAnnotationsOpen] = React.useState(false);
  const [numericalFocusToken, setNumericalFocusToken] = React.useState(0);
  // Color sampler: last pick + readout visibility. The tool is
  // modal (toolbar toggle / ESC); the readout stays until the next pick or
  // the tool is left.
  const [samplerReadout, setSamplerReadout] = React.useState<PixelSample | null>(null);
  // Seam tool (seam-editing E2/E3): ownership target + brush, the constraint
  // overlay URL, and the re-solve indicator driven by the settle frame.
  const [seamTargetId, setSeamTargetId] = React.useState<number | null>(null);
  const [seamRadius, setSeamRadius] = React.useState(24);
  const [seamEraser, setSeamEraser] = React.useState(false);
  const [seamResolving, setSeamResolving] = React.useState(false);
  const [seamOverlay, setSeamOverlay] = React.useState<{
    url: string;
    width: number;
    height: number;
  } | null>(null);
  const [settleToken, setSettleToken] = React.useState(0);
  // Merged photometric carrying the in-flight slider draft (WB /
  // tonemap coalescing). The canvas's live preview applies the draft delta
  // while the gesture is in flight; the committed project state clears it.
  const [photometricDraft, setPhotometricDraft] = React.useState<PhotometricSettingsV1 | null>(
    null,
  );
  const seamOverlayUrlRef = React.useRef<string | null>(null);
  const engineRef = React.useRef<PeEngine | null>(null);
  const overlays = projectState?.project.editor_ui.overlays;

  // Full-frame preview render feedback: the canvas's
  // `editor_render_preview` fetch is a full stitch at output size — show a
  // "Rendering preview…" overlay while it runs and the backend error when it
  // fails, instead of a silent blank canvas.
  const previewRenderStatus = React.useSyncExternalStore(
    subscribePreviewRenderStatus,
    getPreviewRenderStatus,
    getPreviewRenderStatus,
  );

  // Read: solved gains + SeamMap (fallbacks documented in RenderExtras).
  React.useEffect(() => {
    let active = true;
    appInvoke<RenderExtras>("editor_get_render_extras")
      .then((value) => {
        if (active) setExtras(value);
      })
      .catch(() => {
        // Fallbacks apply (project overrides → 1; footprint seams).
      });
    return () => {
      active = false;
    };
  }, [projectState?.dirty]);

  // CP markers come from `cp_list` (on-demand residuals).
  // Refreshes with every project state change (CP edits, optimizer runs);
  // while absent the E4 raw-project fallback draws in the overlay.
  const [cpListPoints, setCpListPoints] = React.useState<CpListEntry[] | null>(null);
  React.useEffect(() => {
    let active = true;
    appInvoke<CpListResponse>("cp_list", {})
      .then((response) => {
        if (active) setCpListPoints(response.points);
      })
      .catch(() => {
        if (active) setCpListPoints(null);
      });
    return () => {
      active = false;
    };
  }, [projectState]);

  // Grid-assistant coverage gaps: missing grid positions draw
  // as dashed rectangles over the panorama. Refreshes with project state so
  // a snap (or re-align) updates the QA view.
  const [gridMissing, setGridMissing] = React.useState<NonNullable<OverlayData["gridMissing"]>>([]);
  React.useEffect(() => {
    let active = true;
    appInvoke<{
      has_solution: boolean;
      rows: Array<{
        pitch_deg: number;
        yaw_offset_deg: number;
        yaw_step_deg: number;
        columns: number;
        filled: number[];
        missing_yaw_deg: number[];
      }>;
    }>("grid_inspect", {})
      .then((report) => {
        if (!active) return;
        const cells: NonNullable<OverlayData["gridMissing"]> = [];
        for (const row of report.rows) {
          for (const yaw of row.missing_yaw_deg) {
            cells.push({
              yawDeg: yaw,
              pitchDeg: row.pitch_deg,
              yawStepDeg: row.yaw_step_deg,
              pitchStepDeg: Math.max(row.yaw_step_deg, 1),
            });
          }
        }
        setGridMissing(cells);
      })
      .catch(() => {
        if (active) setGridMissing([]);
      });
    return () => {
      active = false;
    };
  }, [projectState]);

  const onApplyState = React.useCallback(
    (state: ProjectStateResponse) => applyProjectState(state),
    [applyProjectState],
  );

  // A committed project state supersedes any in-flight slider draft
  // (the coalesced commit's applyState lands here, as does any external
  // refresh — the preview then reconciles from committed values).
  React.useEffect(() => {
    setPhotometricDraft(null);
  }, [projectState]);

  // Color sampler pick (output uv from the engine) → sample_pixel_color →
  // readout. Sampling never mutates the project.
  const onSamplePick = React.useCallback(
    (u: number, v: number) => {
      void (async () => {
        try {
          setSamplerReadout(await appInvoke<PixelSample>("sample_pixel_color", { u, v }));
        } catch (error) {
          setSamplerReadout(null);
          setError(errorMessage(error));
        }
      })();
    },
    [setError],
  );

  // ESC leaves the sampler/seam tools; inert otherwise.
  React.useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setTool((current) => (current === "sampler" || current === "seam" ? "pan" : current));
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, []);

  // Seam tool: keep the ownership target valid as images come and go.
  React.useEffect(() => {
    const images = projectState?.project.images ?? [];
    setSeamTargetId((current) =>
      current !== null && images.some((image) => image.id === current)
        ? current
        : images.length > 0
          ? images[0].id
          : null,
    );
  }, [projectState?.project.images]);

  // Seam tool: the tinted constraint raster overlay (refreshes with every
  // project state change — a stroke commit or undo lands here). URLs are
  // ref-counted; the previous overlay revokes when replaced.
  React.useEffect(() => {
    let active = true;
    appPreviewImage<{ width: number; height: number; constraints_present?: boolean }>(
      "seam_constraint_get_overlay",
      { opacity: 0.55 },
    )
      .then((overlay) => {
        if (!active) {
          revokePreviewUrl(overlay.url);
          return;
        }
        const previous = seamOverlayUrlRef.current;
        seamOverlayUrlRef.current = overlay.url;
        setSeamOverlay({
          url: overlay.url,
          width: overlay.width,
          height: overlay.height,
        });
        if (previous && previous !== overlay.url) revokePreviewUrl(previous);
      })
      .catch(() => {
        if (active) setSeamOverlay(null);
      });
    return () => {
      active = false;
    };
  }, [projectState]);
  React.useEffect(() => {
    return () => {
      if (seamOverlayUrlRef.current) revokePreviewUrl(seamOverlayUrlRef.current);
    };
  }, []);

  // E3: one stroke = one commit = one undo entry backend-side; the re-solve
  // happens through the seam cache key invalidation on the next preview —
  // made visible by requesting one settle frame (which carries the new seam)
  // and showing the re-solving indicator until it lands.
  const commitSeamStroke = React.useCallback(
    async (stroke: SeamStroke) => {
      if (!projectState) {
        // Review smalls 4b: no project state means the stroke payload (base
        // canvas size) cannot be built — surface that instead of silently
        // dropping the painted stroke (the same error surface the IPC
        // failure path below uses).
        setError("No project is open; the seam stroke was discarded.");
        return;
      }
      try {
        const state = await appInvoke<ProjectStateResponse>(
          "seam_constraint_apply_stroke",
          seamStrokePayload(
            stroke,
            projectState.project.editor.output_width,
            projectState.project.editor.output_height,
          ),
        );
        onApplyState(state);
        setSeamResolving(true);
        setSettleToken((token) => token + 1);
      } catch (error) {
        setError(errorMessage(error));
      }
    },
    [projectState, onApplyState, setError],
  );
  const onSeamSettleSettled = React.useCallback(() => setSeamResolving(false), []);

  // F7: a seam-setting change (Enable seam finding, the guard's graph-cut
  // switch, Exposure ▸ Seam Placement) invalidates the solved seam exactly
  // like a constraint stroke does — the displayed seam labels come from the
  // last engine frame and are stale until the next preview re-solves. Make
  // that re-solve visible with the same E3 pattern as the stroke path: the
  // "Re-solving seam…" status and the settle-frame request are committed in
  // ONE update, so the status paints BEFORE the settle fetch (the actual
  // solve) starts, and the status clears when the frame lands (or fails —
  // onSettleFrameSettled fires either way). Triggered on VALUE change only
  // (not on every project state application), so mount, stroke applies and
  // unrelated edits never re-enter it.
  const seamSolveKey = projectState
    ? `${projectState.project.photometric.seam}\u0000${projectState.project.photometric.seam_mode}`
    : null;
  const lastSeamSolveKeyRef = React.useRef<string | null>(null);
  React.useEffect(() => {
    const previous = lastSeamSolveKeyRef.current;
    lastSeamSolveKeyRef.current = seamSolveKey;
    if (seamSolveKey === null || previous === null || previous === seamSolveKey) return;
    setSeamResolving(true);
    setSettleToken((token) => token + 1);
  }, [seamSolveKey]);

  const commitPose = React.useCallback(
    async (imageId: number, yawDeg: number, pitchDeg: number, rollDeg: number) => {
      try {
        const state = await appInvoke<ProjectStateResponse>("project_set_image_pose", {
          image_id: imageId,
          yaw_deg: yawDeg,
          pitch_deg: pitchDeg,
          roll_deg: rollDeg,
        });
        onApplyState(state);
      } catch (error) {
        setError(errorMessage(error));
      }
    },
    [onApplyState, setError],
  );

  const commitGlobalRotation = React.useCallback(
    async (yawDeg: number, pitchDeg: number, rollDeg: number) => {
      try {
        const state = await appInvoke<ProjectStateResponse>("editor_set_rotation", {
          yaw_deg: yawDeg,
          pitch_deg: pitchDeg,
          roll_deg: rollDeg,
        });
        onApplyState(state);
      } catch (error) {
        setError(errorMessage(error));
      }
    },
    [onApplyState, setError],
  );

  const commitCrop = React.useCallback(
    async (rect: { x: number; y: number; width: number; height: number } | null) => {
      try {
        const state = await appInvoke<ProjectStateResponse>(
          rect ? "editor_set_crop_rect" : "editor_reset_crop",
          rect ? { x: rect.x, y: rect.y, width: rect.width, height: rect.height } : undefined,
        );
        onApplyState(state);
      } catch (error) {
        setError(errorMessage(error));
      }
    },
    [onApplyState, setError],
  );

  const commitRectHfov = React.useCallback(
    async (hfovDeg: number) => {
      try {
        const state = await appInvoke<ProjectStateResponse>("editor_set_rectilinear_hfov", {
          hfov_deg: hfovDeg,
        });
        onApplyState(state);
      } catch (error) {
        setError(errorMessage(error));
      }
    },
    [onApplyState, setError],
  );

  const toggleOverlay = async (key: "grid_enabled" | "horizon_enabled", value: boolean) => {
    if (!overlays || !projectState) return;
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_overlays", {
        grid_enabled: key === "grid_enabled" ? value : overlays.grid_enabled,
        grid_density: overlays.grid_density,
        horizon_enabled: key === "horizon_enabled" ? value : overlays.horizon_enabled,
        seam_overlay_enabled: overlays.seam_overlay_enabled,
        seam_overlay_mode: overlays.seam_overlay_mode,
        mask_overlay_enabled: overlays.mask_overlay_enabled,
        exposure_overlay_enabled: overlays.exposure_overlay_enabled,
        exposure_overlay_mode: overlays.exposure_overlay_mode,
        ghost_overlay_enabled: overlays.ghost_overlay_enabled,
        cost_overlay_enabled: overlays.cost_overlay_enabled,
        parallax_overlay_enabled: overlays.parallax_overlay_enabled ?? false,
        parallax_overlay_mode: overlays.parallax_overlay_mode ?? "axis",
      });
      onApplyState(state);
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  const togglePreviewMode = async () => {
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_post_process_preview_mode", {
        preview_mode:
          projectState?.editor_preview_mode === "true_hdr" ? "display_referred" : "true_hdr",
      });
      onApplyState(state);
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  const hasImages = (projectState?.project.images.length ?? 0) > 0;
  const rectilinear = (projectState?.project.editor.projection ?? "")
    .toLowerCase()
    .includes("rect");
  const lineMode = displayMode === "seams" ? "seams" : displayMode === "wires" ? "wires" : "none";
  // The seam tool paints only while the guard allows (backend re-checks too).
  const seamGuard = projectState
    ? evaluateSeamToolGuard({
        seamSetting: projectState.project.photometric.seam,
        seamMode: projectState.project.photometric.seam_mode,
        imageCount: projectState.project.images.length,
        baseWidth: projectState.project.editor.output_width,
        baseHeight: projectState.project.editor.output_height,
      })
    : null;
  const seamPaintState =
    tool === "seam" && seamGuard?.paintingAllowed && seamTargetId !== null
      ? { imageId: seamTargetId, erase: seamEraser, radius: seamRadius }
      : null;
  const seamSectionState: PeSeamToolState = {
    targetImageId: seamTargetId,
    setTargetImageId: setSeamTargetId,
    brushRadius: seamRadius,
    setBrushRadius: setSeamRadius,
    eraser: seamEraser,
    setEraser: setSeamEraser,
    resolving: seamResolving,
  };

  // Numerical Transform menu entry focus hook: the PE window
  // exposes a DOM marker the command bridge can query.
  React.useEffect(() => {
    const handler = () => {
      setActiveSection("numerical_transform");
      setNumericalFocusToken((token) => token + 1);
    };
    window.addEventListener("aurastitch:pe-numerical-transform", handler);
    return () => window.removeEventListener("aurastitch:pe-numerical-transform", handler);
  }, []);

  if (!projectState || !hasImages) {
    return (
      <div className="pe-checker-empty pt-checker flex flex-1 items-center justify-center text-xs opacity-70">
        {tr("No images: add source images and align to edit the panorama.")}
      </div>
    );
  }

  return (
    <div className="pe-root" data-testid="panorama-editor-window">
      <PtToolbar>
        <PtToolbarButton
          glyph={SelectGlyph}
          label={tr("Select")}
          active={tool === "select"}
          title={tr("Select and drag individual images (drags re-pose the image).")}
          onClick={() => setTool("select")}
        />
        <PtToolbarButton
          glyph={PanGlyph}
          label={tr("Pan")}
          active={tool === "pan"}
          title={tr("Pan the view (view-local; never changes the project).")}
          onClick={() => setTool("pan")}
        />
        <PtToolbarButton
          glyph={TargetGlyph}
          label={tr("Center")}
          title={tr("Drag the crosshair triangle to shift the panorama (writes rotation).")}
          onClick={() => {
            setTool("select");
            setActiveSection("numerical_transform");
          }}
        />
        <PtToolbarButton
          glyph={RollGlyph}
          label={tr("Roll")}
          active={tool === "roll"}
          title={tr(
            "Drag horizontally to roll the panorama (writes global roll). Canvas-edge drags stay view-local.",
          )}
          onClick={() => setTool("roll")}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={LevelGlyph}
          label={tr("Level horizon")}
          title={tr("Reset the global roll to level the horizon.")}
          onClick={() => {
            const rot = projectState.project.editor;
            void commitGlobalRotation(rot.global_yaw_deg, rot.global_pitch_deg, 0);
          }}
        />
        <PtToolbarButton
          glyph={ToolbarRerunPlayIcon}
          label={tr("Auto center")}
          title={tr("Auto-center the panorama yaw (analyzes the seam).")}
          onClick={() => {
            void (async () => {
              try {
                const state = await appInvoke<ProjectStateResponse>("editor_auto_center");
                onApplyState(state);
              } catch (error) {
                setError(errorMessage(error));
              }
            })();
          }}
        />
        <PtToolbarButton
          glyph={ToolbarPanoramaEditorIcon}
          label={tr("Reset view")}
          title={tr("Reset the global rotation and view shift.")}
          onClick={() => {
            void (async () => {
              try {
                const state = await appInvoke<ProjectStateResponse>("editor_reset_view");
                onApplyState(state);
              } catch (error) {
                setError(errorMessage(error));
              }
            })();
          }}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={SidebarCropIcon}
          label={tr("Crop rectangle")}
          active={!!projectState.project.editor.crop_rect}
          title={tr(
            "Drag the crop rect handles on the canvas; double-click outside clears the crop.",
          )}
          onClick={() => void commitCrop(null)}
        />
        <PtToolbarButton
          glyph={SidebarControlPointsIcon}
          label={tr("Auto crop")}
          title={tr("Fit the crop rectangle to the panorama content.")}
          onClick={() => {
            void (async () => {
              try {
                const state = await appInvoke<ProjectStateResponse>("editor_auto_crop");
                onApplyState(state);
              } catch (error) {
                setError(errorMessage(error));
              }
            })();
          }}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={ToolbarZoomOutIcon}
          label={tr("Zoom out")}
          title={tr("Zoom the view out (view-local).")}
          disabled={settled.zoom <= ZOOM_MIN}
          onClick={() => engineRef.current?.setZoom(settled.zoom / 1.25)}
        />
        <PtToolbarButton
          glyph={ToolbarZoomInIcon}
          label={tr("Zoom in")}
          title={tr("Zoom the view in (also the mouse wheel; view-local).")}
          disabled={settled.zoom >= ZOOM_MAX}
          onClick={() => engineRef.current?.setZoom(settled.zoom * 1.25)}
        />
        <PtToolbarButton
          glyph={EyeGlyph}
          label={tr("Preview mode")}
          active={projectState.editor_preview_mode === "true_hdr"}
          title={tr("Toggle the post-process preview mode (display referred / true HDR).")}
          onClick={() => void togglePreviewMode()}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={ToolbarViewThumbsIcon}
          label={tr("Warped")}
          active={displayMode === "warped"}
          title={tr("Warped: unblended per-image footprints (the default editor view).")}
          onClick={() => setDisplayMode("warped")}
        />
        <PtToolbarButton
          glyph={ToolbarViewListIcon}
          label={tr("Blended")}
          active={displayMode === "blended"}
          title={tr("Blended preview (feather weights + solved gains).")}
          onClick={() => setDisplayMode("blended")}
        />
        <PtToolbarButton
          glyph={SeamGlyph}
          label={tr("Seams")}
          active={displayMode === "seams"}
          title={tr("Seam lines between image footprints.")}
          onClick={() => setDisplayMode("seams")}
        />
        <PtToolbarButton
          glyph={ToolbarOpenExternalIcon}
          label={tr("Blend wires")}
          active={displayMode === "wires"}
          title={tr("Per-image viewport outlines (blend wires).")}
          onClick={() => setDisplayMode("wires")}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={GridGlyph}
          label={tr("Grid")}
          active={!!overlays?.grid_enabled}
          title={tr("Toggle the alignment grid overlay.")}
          onClick={() => void toggleOverlay("grid_enabled", !overlays?.grid_enabled)}
        />
        <PtToolbarButton
          glyph={LayersGlyph}
          label={tr("Layers")}
          active={layersOpen}
          title={tr("Per-image visibility.")}
          onClick={() => setLayersOpen((open) => !open)}
        />
        <PtToolbarButton
          glyph={InfoDotIcon}
          label={tr("Info")}
          active={infoOpen}
          title={tr("Renderer info and live-mode disclosures.")}
          onClick={() => {
            // Snapshot the live-frame cost at open time (refs must not be
            // read during render).
            setInfoStats(engineRef.current?.renderer?.stats ?? null);
            setInfoOpen((open) => !open);
          }}
        />
        <PtToolbarSeparator />
        {/* AuraStitch quieter group: seam tool, mask brush + annotations. */}
        <PtToolbarButton
          glyph={SeamEditGlyph}
          label={tr("Seam tool")}
          active={tool === "seam"}
          title={tr(
            "Seam constraints: paint output pixels that must render from the selected image (eraser un-pins; ESC exits). Requires seam finding on and the seams view.",
          )}
          onClick={() => {
            if (tool === "seam") {
              setTool("pan");
              return;
            }
            setTool("seam");
            setActiveSection("seam");
            // Constrain what you see: entering the tool switches to the
            // seams display (the constraint overlay rides the seam view).
            setDisplayMode("seams");
          }}
        />
        <PtToolbarButton
          glyph={MaskGlyph}
          label={tr("Mask brush")}
          active={tool === "mask"}
          title={tr("Mask painting tools (AuraStitch section).")}
          onClick={() => {
            setTool("mask");
            setActiveSection("aurastitch");
          }}
        />
        <PtToolbarButton
          glyph={SamplerGlyph}
          label={tr("Color sampler")}
          active={tool === "sampler"}
          title={tr(
            "Color sampler: click the canvas to read the pixel values (8-bit + float + coordinates). ESC or re-click the tool to exit.",
          )}
          onClick={() => {
            setSamplerReadout(null);
            setTool(tool === "sampler" ? "pan" : "sampler");
          }}
        />
        <PtToolbarButton
          glyph={ToolbarViewThumbsIcon}
          label={tr("Annotations")}
          active={annotationsOpen}
          title={tr("Review annotations (notes, markers, lines).")}
          onClick={() => setAnnotationsOpen((open) => !open)}
        />
        <PtToolbarSpacer />
        <span className="pe-capability-chip" data-testid="pe-capability-chip">
          {capability.mode === "webgl2"
            ? tr("GPU live")
            : tr("Compat: {reason}", { reason: capability.reason ?? "engine frames" })}
        </span>
      </PtToolbar>

      <div className="pe-body">
        <div className="pe-canvas-col">
          <PeCanvas
            projectState={projectState}
            extras={extras}
            displayMode={displayMode}
            exposureScale={Math.pow(2, exposureEv)}
            hiddenImageIds={hiddenImageIds}
            tool={tool}
            photometricDraft={photometricDraft}
            cropEditable={rectilinear}
            overlay={{
              showGrid: !!overlays?.grid_enabled,
              gridDensity: overlays?.grid_density ?? 12,
              showHorizon: !!overlays?.horizon_enabled,
              showMarkers: true,
              showOutlines: displayMode === "warped",
              showCropRect: true,
              lineMode,
              showControlPoints: true,
              controlPoints: cpListPoints,
              gridMissing,
            }}
            onPoseCommit={(id, y, p, r) => void commitPose(id, y, p, r)}
            onGlobalRotationCommit={(y, p, r) => void commitGlobalRotation(y, p, r)}
            onCropCommit={(rect) => void commitCrop(rect)}
            onRectHfovCommit={(hfov) => void commitRectHfov(hfov)}
            onSamplePick={onSamplePick}
            seamTool={seamPaintState}
            onSeamStrokeCommit={(stroke) => void commitSeamStroke(stroke)}
            constraintOverlay={seamOverlay}
            settleRequestToken={settleToken}
            onSettleFrameSettled={onSeamSettleSettled}
            onSettledChange={setSettled}
            onCapability={(mode, reason) => setCapability({ mode, reason })}
            engineRef={(engine) => {
              engineRef.current = engine;
              // CI readback seam (GL-parity fixtures): exposes the
              // live engine to e2e/pe-gl-parity.spec.ts for deterministic
              // draw() + toDataURL captures (Renderer.draw is the documented
              // CI readback path). Reference only — tooling seam, same spirit
              // as the browser-mock's window.__AURASTITCH_PROFILE__.
              (window as unknown as { __peEngine?: PeEngine | null }).__peEngine = engine;
            }}
          />
          {previewRenderStatus.inFlight > 0 ? (
            <div className="pe-render-status" data-testid="pe-render-status" role="status">
              <span className="pe-render-spinner" aria-hidden="true" />
              {tr("Rendering preview…")}
            </div>
          ) : previewRenderStatus.lastError ? (
            <div
              className="pe-render-status pe-render-status-error"
              data-testid="pe-render-status-error"
              role="alert"
              title={previewRenderStatus.lastError}
            >
              {tr("Preview render failed: {error}", {
                error: previewRenderStatus.lastError,
              })}
            </div>
          ) : null}
          {layersOpen ? (
            <LayersPopover
              projectState={projectState}
              hiddenImageIds={hiddenImageIds}
              setHiddenImageIds={setHiddenImageIds}
              onClose={() => setLayersOpen(false)}
            />
          ) : null}
          {infoOpen ? (
            <div className="pe-popover" data-testid="pe-info-popover">
              <div className="pe-field-label">{tr("Renderer")}</div>
              <div className="pe-disclosure">
                {capability.mode === "webgl2"
                  ? tr(
                      "Live WebGL2 renderer — a 1:1 port of the engine's per-pixel inverse mapping.",
                    )
                  : tr("Compat mode: engine frames (no WebGL2 in this environment).")}
              </div>
              <div className="pe-disclosure">
                ⓘ{" "}
                {tr(
                  "Local warp displacement, patches, mask/seam-transition blend weights, multiband and exposure-fusion refinements render on settle (engine frame), not live.",
                )}
              </div>
              <div className="pe-disclosure">
                ⓘ{" "}
                {tr(
                  "The settle frame replaces the live render only at the default (identity) view; panned or zoomed views keep the live render.",
                )}
              </div>
              <div className="pe-disclosure">
                {tr("Zoom: {zoom}x", { zoom: settled.zoom.toFixed(2) })}
              </div>
              {infoStats && infoStats.frames > 0 ? (
                <div className="pe-disclosure" data-testid="pe-frame-stats">
                  {tr("Frame: {ms} ms · {drawn}/{total} images drawn · {frames} frames", {
                    ms: infoStats.lastFrameMs.toFixed(1),
                    drawn: infoStats.imagesDrawn,
                    total: infoStats.imagesDrawn + infoStats.imagesCulled,
                    frames: infoStats.frames,
                  })}
                </div>
              ) : null}
            </div>
          ) : null}
          {annotationsOpen ? (
            <AnnotationsPopover
              projectState={projectState}
              onApplyState={onApplyState}
              onClose={() => setAnnotationsOpen(false)}
            />
          ) : null}
          {tool === "sampler" && samplerReadout ? (
            <div className="pe-popover" data-testid="pe-sampler-readout">
              <div className="pe-field-label">{tr("Color sampler")}</div>
              <div className="pe-field-row">
                <SamplerSwatch rgb8={samplerReadout.rgb8} />
                <span data-testid="pe-sampler-rgb8">
                  {samplerReadout.rgb8[0]}, {samplerReadout.rgb8[1]}, {samplerReadout.rgb8[2]}
                </span>
              </div>
              <div className="pe-disclosure" data-testid="pe-sampler-float">
                {tr("float: {r}, {g}, {b}", {
                  r: samplerReadout.rgb_f32[0].toFixed(4),
                  g: samplerReadout.rgb_f32[1].toFixed(4),
                  b: samplerReadout.rgb_f32[2].toFixed(4),
                })}
              </div>
              <div className="pe-disclosure" data-testid="pe-sampler-coords">
                {tr("uv: {u}, {v} · base px: {x}, {y}", {
                  u: samplerReadout.u.toFixed(4),
                  v: samplerReadout.v.toFixed(4),
                  x: samplerReadout.x_base,
                  y: samplerReadout.y_base,
                })}
              </div>
              <div className="pe-disclosure" data-testid="pe-sampler-mode">
                {tr("Sampled: {mode}", {
                  mode: tr(
                    PREVIEW_MODE_LABEL_KEYS[samplerReadout.preview_mode] ??
                      samplerReadout.preview_mode,
                  ),
                })}
              </div>
            </div>
          ) : null}
        </div>

        <PeSections
          projectState={projectState}
          activeSection={activeSection}
          onSelectSection={(id) => setActiveSection((current) => (current === id ? null : id))}
          exposureEv={exposureEv}
          onExposureEv={setExposureEv}
          onApplyState={onApplyState}
          onError={(message) => setError(message)}
          numericalFocusToken={numericalFocusToken}
          onPhotometricDraftChange={setPhotometricDraft}
          seam={seamSectionState}
          seamImages={projectState.project.images}
        />
      </div>
    </div>
  );
}

function LayersPopover(props: {
  projectState: ProjectStateResponse;
  hiddenImageIds: Set<number>;
  setHiddenImageIds: (next: Set<number>) => void;
  onClose: () => void;
}) {
  const tr = useTr();
  return (
    <div className="pe-popover" data-testid="pe-layers-popover">
      <div className="pe-field-label">{tr("Layers")}</div>
      {props.projectState.project.images.map((image, index) => (
        <label key={image.id} className="pe-field-row">
          <input
            type="checkbox"
            checked={!props.hiddenImageIds.has(image.id)}
            onChange={(event) => {
              const next = new Set(props.hiddenImageIds);
              if (event.target.checked) next.delete(image.id);
              else next.add(image.id);
              props.setHiddenImageIds(next);
            }}
          />
          <span>
            {index + 1}. {pathBaseName(image.image.path)}
          </span>
        </label>
      ))}
      <button type="button" className="pt-collapse-btn" onClick={props.onClose}>
        {tr("Close")}
      </button>
    </div>
  );
}
