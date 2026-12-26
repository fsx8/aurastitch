/**
 * Detail Viewer window content: the 1:1 zoomed
 * companion view via the existing `detail_view_render` IPC, a minimal
 * toolbar, and the AuraStitch patch/retouch rehost (patch list popover over
 * the unchanged `project_*_patch*` commands). The retired RetouchTab chrome's
 * surface lives here now.
 *
 * for spherical (360°×180°) outputs the canvas additionally hosts
 * the virtual-camera rectilinear view driven by the sidebar "View" section
 * (`workbench/detailViewer`): yaw/pitch/diagonal-FoV sampled frontend-only over
 * the already-rendered stitched preview (no engine round-trip). Planar
 * outputs keep the flat pixel-zoom patch frame.
 */

import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse, Patch } from "../../app/types";
import { useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { appInvoke, appPreviewImage, revokePreviewUrl } from "../../runtime";
import { pickSaveFile } from "../../tauriDialogs";
import { renderRectilinearView, DV_DEFAULT_VIEW, type DvViewState } from "../detailViewer/viewMath";
import { ViewSection } from "../detailViewer/ViewSection";
import { type PtIconProps, ToolbarZoomInIcon, ToolbarZoomOutIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtToolbar, PtToolbarButton, PtToolbarSeparator } from "../widgets/PtToolbar";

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
function EyeGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path d="M2 10s3-5 8-5 8 5 8 5-3 5-8 5-8-5-8-5z" stroke="currentColor" strokeWidth="1.4" />
      <circle cx="10" cy="10" r="2" fill="currentColor" />
    </svg>
  );
}
function PatchGlyph(props: PtIconProps) {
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
      <path d="M3 10h14M10 3v14" stroke="currentColor" strokeWidth="1" opacity="0.6" />
    </svg>
  );
}
function SnapshotGlyph(props: PtIconProps) {
  return (
    <svg width={props.size} height={props.size} viewBox="0 0 20 20" fill="none" aria-hidden="true">
      <path
        d="M3 7l2-3h10l2 3v8a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V7z"
        stroke="currentColor"
        strokeWidth="1.3"
        fill="none"
      />
      <circle cx="10" cy="11" r="3" stroke="currentColor" strokeWidth="1.3" fill="none" />
    </svg>
  );
}

const DV_ZOOM_STEPS = [1, 2, 4, 8];

export function DetailViewerWindow() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const detailViewer = projectState?.project.editor_ui.detail_viewer;

  const [uv, setUv] = React.useState<{ u: number; v: number }>({ u: 0.5, v: 0.5 });
  const [zoom, setZoom] = React.useState(detailViewer?.zoom ?? 1);
  const [mode, setMode] = React.useState<"zoom" | "perspective">(detailViewer?.mode ?? "zoom");
  const [patchesOpen, setPatchesOpen] = React.useState(false);
  const [busy, setBusy] = React.useState(false);
  const frameRef = React.useRef<HTMLImageElement | null>(null);
  const urlRef = React.useRef<string | null>(null);
  const reqIdRef = React.useRef(0);

  // virtual camera (View section): view-local yaw/pitch/FoV, the
  // rectilinear canvas it drives, and the stitched-preview pixels it samples.
  const editor = projectState?.project.editor;
  const crop = editor?.crop_rect;
  // The local virtual camera assumes its texture spans the entire sphere.
  // A cropped panorama must stay on the backend's crop-aware detail path.
  const spherical =
    editor?.projection === "spherical" &&
    editor.output_width === editor.output_height * 2 &&
    (editor.projection_settings?.equirectangular_compression ?? 0) === 0 &&
    (!crop ||
      (crop.x === 0 &&
        crop.y === 0 &&
        crop.width === editor.output_width &&
        crop.height === editor.output_height));
  const [view, setView] = React.useState<DvViewState>(DV_DEFAULT_VIEW);
  const [viewSectionOpen, setViewSectionOpen] = React.useState(false);
  const [panoSource, setPanoSource] = React.useState<{
    data: Uint8ClampedArray;
    width: number;
    height: number;
  } | null>(null);
  const viewCanvasRef = React.useRef<HTMLCanvasElement | null>(null);

  // The persisted window layout can mount this window before the project
  // state arrives, so the initial useState fallbacks (1 / zoom) would stick
  // even though the project stores the real viewer settings. Adopt the
  // project's stored zoom/mode once they first appear; afterwards the local
  // state is authoritative and every change persists immediately through
  // editor_set_detail_viewer (stepZoom/toggleMode), so this never fights the
  // user.
  const adoptedViewerRef = React.useRef(false);
  React.useEffect(() => {
    if (adoptedViewerRef.current || !detailViewer) return;
    adoptedViewerRef.current = true;
    if (detailViewer.zoom != null) setZoom(detailViewer.zoom);
    if (detailViewer.mode != null) setMode(detailViewer.mode);
  }, [detailViewer]);

  const fetchFrame = React.useCallback(async () => {
    const reqId = ++reqIdRef.current;
    setBusy(true);
    try {
      const result = await appPreviewImage<{ width: number; height: number }>(
        "detail_view_render",
        {
          u: uv.u,
          v: uv.v,
          patch_w: 512,
          patch_h: 512,
          mode,
          zoom,
          preferred_source_id: detailViewer?.source_image_id ?? null,
          stitched: true,
        },
      );
      if (reqId !== reqIdRef.current) {
        revokePreviewUrl(result.url);
        return;
      }
      const previous = urlRef.current;
      urlRef.current = result.url;
      if (frameRef.current) frameRef.current.src = result.url;
      if (previous && previous !== result.url) revokePreviewUrl(previous);
    } catch (error) {
      if (reqId === reqIdRef.current) setError(errorMessage(error));
    } finally {
      if (reqId === reqIdRef.current) setBusy(false);
    }
    // `projectState` is intentionally in the dependency array even though
    // the callback body does not read it: the detail viewer must re-issue
    // `detail_view_render` whenever the project state changes (stitch
    // params/masks/patches edits), which is the audit-A10 refresh contract.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [uv.u, uv.v, mode, zoom, detailViewer?.source_image_id, projectState, setError]);

  React.useEffect(() => {
    void fetchFrame();
  }, [fetchFrame]);

  React.useEffect(() => {
    return () => {
      // Invalidate any in-flight fetch first: otherwise it completes after
      // the cleanup, stores a fresh blob in urlRef, and leaks it (nothing
      // will ever revoke it — frameRef is gone).
      reqIdRef.current += 1;
      revokePreviewUrl(urlRef.current);
      urlRef.current = null;
    };
  }, []);

  // Stitched-preview fetch for the virtual camera: the existing
  // `editor_render_preview` frame (the PE compat path's command, debounced
  // latest-wins the same way) decoded to pixels on an offscreen canvas. Pure
  // frontend sampling — no engine round-trip per view change. Best-effort:
  // failures keep the fallback fill (no error surface for preview-grade UI).
  React.useEffect(() => {
    if (!spherical) {
      setPanoSource(null);
      return;
    }
    let cancelled = false;
    let frameUrl: string | null = null;
    let released = false;
    const release = () => {
      if (frameUrl && !released) {
        released = true;
        revokePreviewUrl(frameUrl);
      }
    };
    const timer = window.setTimeout(async () => {
      try {
        const frame = await appPreviewImage<{ width: number; height: number }>(
          "editor_render_preview",
          { max_dimension: 2048 },
        );
        frameUrl = frame.url;
        if (cancelled) {
          release();
          return;
        }
        const image = new Image();
        image.onload = () => {
          try {
            if (cancelled) return;
            const w = image.naturalWidth || frame.width || 1;
            const h = image.naturalHeight || frame.height || 1;
            const scratch = document.createElement("canvas");
            scratch.width = w;
            scratch.height = h;
            const ctx = scratch.getContext("2d", { willReadFrequently: true });
            // jsdom (and any host without a 2D backend) cannot decode: the
            // view stays on the fallback fill and the patch path is unaffected.
            if (!ctx) return;
            ctx.drawImage(image, 0, 0);
            const pixels = ctx.getImageData(0, 0, w, h);
            setPanoSource({ data: pixels.data, width: w, height: h });
          } finally {
            release();
          }
        };
        image.onerror = () => release();
        image.src = frame.url;
      } catch {
        release();
      }
    }, 250);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      release();
    };
  }, [spherical, projectState]);

  const drawVirtualView = React.useCallback(() => {
    const canvas = viewCanvasRef.current;
    if (!canvas || !spherical) return;
    const width = canvas.clientWidth > 0 ? canvas.clientWidth : 512;
    const height = canvas.clientHeight > 0 ? canvas.clientHeight : 512;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.fillStyle = "rgb(47, 47, 47)";
    ctx.fillRect(0, 0, width, height);
    const imageData = ctx.createImageData(width, height);
    renderRectilinearView(
      imageData.data,
      width,
      height,
      panoSource?.data ?? null,
      panoSource?.width ?? 0,
      panoSource?.height ?? 0,
      view,
    );
    ctx.putImageData(imageData, 0, 0);
  }, [spherical, panoSource, view]);

  React.useEffect(() => {
    drawVirtualView();
  }, [drawVirtualView]);

  React.useEffect(() => {
    if (!spherical || typeof ResizeObserver === "undefined") return;
    const canvas = viewCanvasRef.current;
    if (!canvas) return;
    const observer = new ResizeObserver(() => drawVirtualView());
    observer.observe(canvas);
    return () => observer.disconnect();
  }, [spherical, drawVirtualView]);

  if (!projectState || projectState.project.images.length === 0) {
    return (
      <div className="pt-checker flex flex-1 items-center justify-center text-xs opacity-70">
        {tr("No images: add source images to inspect details.")}
      </div>
    );
  }

  const stepZoom = async (direction: 1 | -1) => {
    const current = DV_ZOOM_STEPS.indexOf(zoom);
    const nextIndex =
      current === -1 ? 0 : Math.min(DV_ZOOM_STEPS.length - 1, Math.max(0, current + direction));
    const next = DV_ZOOM_STEPS[nextIndex];
    setZoom(next);
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_detail_viewer", {
        mode: null,
        zoom: next,
        source_image_id: detailViewer?.source_image_id ?? null,
      });
      applyProjectState(state);
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  const toggleMode = async () => {
    const next = mode === "zoom" ? "perspective" : "zoom";
    setMode(next);
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_detail_viewer", {
        mode: next,
        zoom: null,
        source_image_id: detailViewer?.source_image_id ?? null,
      });
      applyProjectState(state);
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  // Snapshot export: render the currently visible
  // patch through the pipeline's native-resolution detail render (not a
  // canvas grab) and write it to the user-picked path. Same u/v/mode/zoom the
  // window displays; the dialog supplies the typed save path.
  const saveSnapshot = async () => {
    setError(null);
    try {
      const suggested = `detail-view-u${uv.u.toFixed(3)}-v${uv.v.toFixed(3)}-${mode}-z${zoom}.png`;
      const picked = await pickSaveFile({
        title: tr("Save snapshot…"),
        defaultPath: suggested,
        filters: [{ name: "PNG", extensions: ["png"] }],
      });
      if (!picked) return;
      const result = await appInvoke<{ width: number; height: number; path: string }>(
        "detail_view_save_snapshot",
        {
          u: uv.u,
          v: uv.v,
          patch_w: 512,
          patch_h: 512,
          mode,
          zoom,
          preferred_source_id: detailViewer?.source_image_id ?? null,
          stitched: true,
          out_path: picked,
        },
      );
      setError(
        tr("Snapshot written: {path} ({width}×{height})", {
          path: result.path,
          width: result.width,
          height: result.height,
        }),
      );
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  return (
    <div className="dv-root" data-testid="detail-viewer-window">
      <PtToolbar>
        <PtToolbarButton
          glyph={PanGlyph}
          label={tr("Pan")}
          active
          title={tr("Drag to move the sample point.")}
        />
        <PtToolbarButton
          glyph={EyeGlyph}
          label={tr("Perspective")}
          active={mode === "perspective"}
          title={tr("Toggle perspective/zoom sample mode.")}
          onClick={() => void toggleMode()}
        />
        <PtToolbarSeparator />
        <PtToolbarButton
          glyph={ToolbarZoomOutIcon}
          label={tr("Zoom out")}
          disabled={zoom <= DV_ZOOM_STEPS[0]}
          onClick={() => void stepZoom(-1)}
        />
        <PtToolbarButton
          glyph={ToolbarZoomInIcon}
          label={tr("Zoom in")}
          disabled={zoom >= DV_ZOOM_STEPS[DV_ZOOM_STEPS.length - 1]}
          onClick={() => void stepZoom(1)}
        />
        <PtToolbarSeparator />
        {/* AuraStitch: patch/retouch tools (rehost of the retired RetouchTab). */}
        <PtToolbarButton
          glyph={PatchGlyph}
          label={tr("Patches")}
          active={patchesOpen}
          title={tr("Patch list: reorder, toggle, and review non-destructive patches.")}
          onClick={() => setPatchesOpen((open) => !open)}
        />
        <PtToolbarButton
          glyph={SnapshotGlyph}
          label={tr("Save snapshot…")}
          title={tr("Render the visible patch at native resolution and save it as a PNG.")}
          onClick={() => void saveSnapshot()}
        />
      </PtToolbar>

      <div className="dv-body">
        <div
          className="dv-canvas-host"
          data-testid="dv-canvas"
          onPointerDown={(event) => {
            const rect = event.currentTarget.getBoundingClientRect();
            setUv({
              u: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)),
              v: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)),
            });
          }}
        >
          <img ref={frameRef} className="dv-frame" alt="" data-busy={busy || undefined} />
          <div className="dv-crosshair-h" />
          <div className="dv-crosshair-v" />
          {patchesOpen ? (
            <PatchListPopover
              projectState={projectState}
              onApplyState={applyProjectState}
              onClose={() => setPatchesOpen(false)}
            />
          ) : null}
          {spherical ? (
            // virtual camera: rectilinear sampling of the stitched
            // preview (drawn by `drawVirtualView`). Sits above the patch frame;
            // the sample-point crosshair/patch pipeline underneath keeps
            // driving `detail_view_render` + snapshots unchanged.
            <canvas
              ref={viewCanvasRef}
              className="dv-view-canvas"
              data-testid="dv-view-canvas"
              data-view={`${view.yawDeg},${view.pitchDeg},${view.fovDeg}`}
            />
          ) : null}
        </div>
        <div className="dv-sidebar" data-testid="dv-sidebar">
          <ViewSection
            expanded={viewSectionOpen}
            onToggleExpanded={() => setViewSectionOpen((open) => !open)}
            view={view}
            onViewChange={setView}
            spherical={spherical}
          />
        </div>
      </div>
    </div>
  );
}

function PatchListPopover(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const setError = useAppStore((store) => store.setError);
  const patches: Patch[] = props.projectState.project.patches ?? [];

  const run = async (command: string, args: Record<string, unknown>) => {
    try {
      const state = await appInvoke<ProjectStateResponse>(command, args);
      props.onApplyState(state);
    } catch (error) {
      setError(errorMessage(error));
    }
  };

  const ids = patches.map((patch) => patch.id);

  return (
    <div className="pe-popover" data-testid="dv-patch-popover">
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Patches")}</span>
        <button type="button" className="pt-collapse-btn" onClick={props.onClose}>
          {tr("Close")}
        </button>
      </div>
      {patches.length === 0 ? (
        <div className="pe-disclosure">{tr("No patches yet.")}</div>
      ) : (
        patches.map((patch, index) => (
          <div key={patch.id} className="pe-field-row">
            <input
              type="checkbox"
              checked={patch.enabled}
              onChange={(event) =>
                void run("project_update_patch", {
                  patch: { ...patch, enabled: event.target.checked },
                })
              }
              aria-label={tr("Enable patch")}
            />
            <span className="pe-field-label" title={patch.name}>
              {index + 1}. {patch.name}
            </span>
            <PtButton
              title={tr("Move patch up")}
              disabled={index === 0}
              onClick={() => {
                const next = [...ids];
                const [moved] = next.splice(index, 1);
                next.splice(index - 1, 0, moved);
                void run("project_reorder_patches", { new_ids: next });
              }}
            >
              ↑
            </PtButton>
            <PtButton
              title={tr("Move patch down")}
              disabled={index === ids.length - 1}
              onClick={() => {
                const next = [...ids];
                const [moved] = next.splice(index, 1);
                next.splice(index + 1, 0, moved);
                void run("project_reorder_patches", { new_ids: next });
              }}
            >
              ↓
            </PtButton>
            <PtButton
              title={tr("Remove patch")}
              onClick={() => void run("project_remove_patch", { patch_id: patch.id })}
            >
              ✕
            </PtButton>
          </div>
        ))
      )}
      <PtButton
        title={tr("Add a nadir patch covering the bottom of the panorama")}
        onClick={() => void run("project_add_nadir_patch", { size: 512 })}
      >
        {tr("Add nadir patch")}
      </PtButton>
      <div className="pe-disclosure">
        ⓘ{" "}
        {tr(
          "Patch pixels render in the engine output (and on the PE settle frame), not in the live preview.",
        )}
      </div>
    </div>
  );
}
