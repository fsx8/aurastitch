import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke, appPreviewImage, revokePreviewUrl, type PreviewImage } from "../../runtime";
import { RefreshIcon, SunIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import { fileNameOf, PtPreviewThumb } from "./PtPreviewThumb";

/**
 * Crop panel: top thumbnail strip, large preview
 * with the dashed crop rect, the "Cropping:" px fields + "No Crop", and the
 * bottom bar (refresh, A/C toggles, zoom, EV slider).
 *
 * Engine mapping (documented deviation): the engine backs exactly one
 * panorama-level crop (`editor.crop_rect`, ADR-0004) — per-image "individual
 * position" crops do not exist, so "Individual position" and the strip's
 * per-image crop affordance are honest no-ops. When a source image
 * is selected in the strip the large view shows that image (read-only, no
 * overlay); the panorama view — the first, pinned strip entry — hosts the
 * draggable dashed rect. Drag commits through `editor_set_crop_rect`, "No
 * Crop" through `editor_reset_crop`. The EV slider is view-only (local CSS
 * filter).
 */

type Rect = { x: number; y: number; width: number; height: number };

/** Editor preview render through the binary seam (mock answers base64). */
function useEditorPreview(maxDimension = 1024) {
  const [frame, setFrame] = React.useState<{ url: string; width: number; height: number } | null>(
    null,
  );
  const [epoch, setEpoch] = React.useState(0);
  React.useEffect(() => {
    let canceled = false;
    let loaded: string | null = null;
    appPreviewImage("editor_render_preview", { max_dimension: maxDimension })
      .then((result: PreviewImage) => {
        if (canceled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setFrame({
          url: result.url,
          // Envelope meta carries the render size as width/height; the mocked
          // JSON answers the same keys (preview_* are the fixed-dims commands).
          width: Number(result.width ?? result.preview_width ?? 0),
          height: Number(result.height ?? result.preview_height ?? 0),
        });
      })
      .catch(() => {
        if (!canceled) setFrame(null);
      });
    return () => {
      canceled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [maxDimension, epoch]);
  return { frame, refresh: () => setEpoch((e) => e + 1) };
}

/** Source-image preview for the strip's read-only per-image view. */
function useSourcePreview(path: string | null) {
  const [frame, setFrame] = React.useState<{ url: string; width: number; height: number } | null>(
    null,
  );
  React.useEffect(() => {
    let canceled = false;
    let loaded: string | null = null;
    if (!path) {
      setFrame(null);
      return undefined;
    }
    appPreviewImage("load_image_preview", { path, max_dimension: 1024 })
      .then((result: PreviewImage) => {
        if (canceled) {
          revokePreviewUrl(result.url);
          return;
        }
        loaded = result.url;
        setFrame({
          url: result.url,
          width: Number(result.preview_width ?? 0),
          height: Number(result.preview_height ?? 0),
        });
      })
      .catch(() => {
        if (!canceled) setFrame(null);
      });
    return () => {
      canceled = true;
      if (loaded) revokePreviewUrl(loaded);
    };
  }, [path]);
  return frame;
}

export function CropPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const project = projectState?.project ?? null;
  const editor = project?.editor ?? null;
  const crop: Rect | null = editor?.crop_rect ?? null;

  const [selectedImageId, setSelectedImageId] = React.useState<number | null>(null);
  const [zoom, setZoom] = React.useState<"fit" | "100">("fit");
  const [ev, setEv] = React.useState(0);
  const [draftRect, setDraftRect] = React.useState<Rect | null>(null);
  // Display aids (view-only CSS approximations, per the panel doc comment):
  // A = approximate auto-contrast, C = contrast boost. Never project state.
  const [aidAutoContrast, setAidAutoContrast] = React.useState(false);
  const [aidContrast, setAidContrast] = React.useState(false);
  // Ref mirror of the draft: the pointer-up handler closes over it so the
  // final rect commits even though onMove only set state.
  const draftRectRef = React.useRef<Rect | null>(null);
  const canvasRef = React.useRef<HTMLDivElement | null>(null);

  const { frame: editorFrame, refresh } = useEditorPreview();
  const selectedImage =
    selectedImageId != null
      ? (project?.images.find((image) => image.id === selectedImageId) ?? null)
      : null;
  const sourceFrame = useSourcePreview(selectedImage?.image.path ?? null);

  if (!project || !editor || project.images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const baseW = Math.max(1, editor.output_width);
  const baseH = Math.max(1, editor.output_height);
  const view = selectedImage ? sourceFrame : editorFrame;
  const viewW = view?.width ?? 0;
  const scale = viewW > 0 ? viewW / baseW : 0;

  const commitCrop = async (rect: Rect | null) => {
    setError(null);
    try {
      const state = await appInvoke<ProjectStateResponse>(
        rect ? "editor_set_crop_rect" : "editor_reset_crop",
        rect ? { x: rect.x, y: rect.y, width: rect.width, height: rect.height } : undefined,
      );
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const onCanvasPointerDown = (event: React.PointerEvent) => {
    if (selectedImage || !editorFrame || scale <= 0) return;
    const bounds = canvasRef.current?.getBoundingClientRect();
    if (!bounds) return;
    const startX = (event.clientX - bounds.left) / scale;
    const startY = (event.clientY - bounds.top) / scale;
    const inside =
      crop &&
      startX >= crop.x &&
      startX <= crop.x + crop.width &&
      startY >= crop.y &&
      startY <= crop.y + crop.height;
    const orig: Rect = inside ? { ...crop } : { x: startX, y: startY, width: 0, height: 0 };

    const clampRect = (rect: Rect): Rect => ({
      x: Math.min(Math.max(0, rect.x), Math.max(0, baseW - 1)),
      y: Math.min(Math.max(0, rect.y), Math.max(0, baseH - 1)),
      width: Math.min(Math.max(1, rect.width), baseW),
      height: Math.min(Math.max(1, rect.height), baseH),
    });
    const onMove = (moveEvent: PointerEvent) => {
      const mx = (moveEvent.clientX - bounds.left) / scale;
      const my = (moveEvent.clientY - bounds.top) / scale;
      let next: Rect;
      if (inside) {
        next = clampRect({ ...orig, x: orig.x + (mx - startX), y: orig.y + (my - startY) });
      } else {
        const x0 = Math.min(orig.x, mx);
        const x1 = Math.max(orig.x, mx);
        const y0 = Math.min(orig.y, my);
        const y1 = Math.max(orig.y, my);
        next = clampRect({ x: x0, y: y0, width: x1 - x0, height: y1 - y0 });
      }
      // Live draft in state (re-render churn is fine at preview scale).
      draftRectRef.current = next;
      setDraftRect(next);
    };
    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      setDraftRect(null);
      // Commit the dragged/drawn rect (the doc comment and the E2 NOTES both
      // promise "drag commits through editor_set_crop_rect"): the draft was
      // view-only, so without this the rect snaps back on release.
      const committed = draftRectRef.current;
      if (committed && committed.width >= 1 && committed.height >= 1) {
        // editor_set_crop_rect takes u32 args; drag coordinates are
        // fractional (pointer position / preview scale) and a raw float
        // payload is rejected by serde — round like commitField does.
        void commitCrop({
          x: Math.round(committed.x),
          y: Math.round(committed.y),
          width: Math.round(committed.width),
          height: Math.round(committed.height),
        });
      }
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
  };

  const shown: Rect | null = selectedImage ? null : crop;
  const cropLeft = shown ? shown.x : 0;
  const cropTop = shown ? shown.y : 0;
  const cropRight = shown ? shown.x + shown.width : 0;
  const cropBottom = shown ? shown.y + shown.height : 0;

  const commitField = (patch: Partial<{ x: number; y: number; width: number; height: number }>) => {
    if (!shown) return;
    const x = Math.round(patch.x ?? shown.x);
    const y = Math.round(patch.y ?? shown.y);
    const width = Math.round(patch.width ?? shown.width);
    const height = Math.round(patch.height ?? shown.height);
    if (width < 1 || height < 1) return;
    void commitCrop({
      x: Math.max(0, Math.min(x, baseW - 1)),
      y: Math.max(0, Math.min(y, baseH - 1)),
      width: Math.min(width, baseW),
      height: Math.min(height, baseH),
    });
  };

  const imageStyle: React.CSSProperties | undefined =
    zoom === "100" && view
      ? { width: view.width, height: view.height, maxWidth: "none" }
      : undefined;
  const displayW = zoom === "100" ? (view?.width ?? 0) : undefined;

  return (
    <div className="pt-crop" data-testid="crop-panel">
      <div className="pt-crop-strip">
        <button
          type="button"
          className={
            selectedImageId === null
              ? "pt-assistant-thumb pt-crop-strip-active"
              : "pt-assistant-thumb"
          }
          onClick={() => setSelectedImageId(null)}
          title={tr("Panorama view — edit the output crop here.")}
        >
          <div className="pt-thumb pt-thumb-pano">{tr("Pano")}</div>
        </button>
        {project.images.map((image) => (
          <button
            key={image.id}
            type="button"
            className={
              selectedImageId === image.id
                ? "pt-assistant-thumb pt-crop-strip-active"
                : "pt-assistant-thumb"
            }
            onClick={() => setSelectedImageId(image.id)}
            title={fileNameOf(image.image.path)}
          >
            <PtPreviewThumb
              imageId={image.id}
              path={image.image.path}
              maxDimension={72}
              alt={fileNameOf(image.image.path)}
            />
          </button>
        ))}
      </div>

      <div className="pt-crop-main">
        <div
          ref={canvasRef}
          className={
            selectedImage ? "pt-crop-canvas" : "pt-crop-canvas pt-crop-canvas-editable pt-checker"
          }
          onPointerDown={onCanvasPointerDown}
          data-zoom={zoom}
        >
          {view ? (
            <div className="pt-crop-stage" style={imageStyle ? { width: displayW } : undefined}>
              <img
                src={view.url}
                alt={selectedImage ? fileNameOf(selectedImage.image.path) : tr("Panorama preview")}
                draggable={false}
                style={{
                  filter:
                    [
                      ev !== 0 ? `brightness(${1 + ev / 10})` : "",
                      aidAutoContrast ? "contrast(1.3) saturate(1.08)" : "",
                      aidContrast ? "contrast(1.6)" : "",
                    ]
                      .filter(Boolean)
                      .join(" ") || undefined,
                  ...imageStyle,
                }}
              />
              {!selectedImage && (draftRect ?? shown) && scale > 0 ? (
                <div
                  className="pt-crop-rect"
                  style={{
                    left: `${(draftRect ?? shown)!.x * scale}px`,
                    top: `${(draftRect ?? shown)!.y * scale}px`,
                    width: `${(draftRect ?? shown)!.width * scale}px`,
                    height: `${(draftRect ?? shown)!.height * scale}px`,
                  }}
                />
              ) : null}
            </div>
          ) : (
            <div className="pt-crop-loading">{tr("Rendering preview…")}</div>
          )}
        </div>
        {selectedImage ? (
          <div className="pt-crop-note">
            {tr(
              "Crop applies to the panorama output — select the Pano entry to edit it. Per-image crop is not supported (disabled).",
            )}
          </div>
        ) : null}
      </div>

      <div className="pt-crop-side">
        <div className="pt-field-label">{tr("Cropping:")}</div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Left:")}</span>
          <PtNumberField
            value={Math.round(cropLeft)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ x: value })}
          />
        </div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Right:")}</span>
          <PtNumberField
            value={Math.round(cropRight)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ width: value - Math.round(cropLeft) })}
          />
        </div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Top:")}</span>
          <PtNumberField
            value={Math.round(cropTop)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ y: value })}
          />
        </div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Bottom:")}</span>
          <PtNumberField
            value={Math.round(cropBottom)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ height: value - Math.round(cropTop) })}
          />
        </div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Width:")}</span>
          <PtNumberField
            value={Math.round(shown ? shown.width : 0)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ width: value })}
          />
        </div>
        <div className="pt-crop-field-row">
          <span className="pt-crop-field-label">{tr("Height:")}</span>
          <PtNumberField
            value={Math.round(shown ? shown.height : 0)}
            min={0}
            disabled={!shown}
            onCommit={(value) => commitField({ height: value })}
          />
        </div>
        <PtCheckbox
          label={tr("Individual position")}
          checked={false}
          disabled
          onChange={() => {}}
          title={tr(
            "Per-image crop positions have no engine counterpart — the crop applies to the panorama output.",
          )}
        />
        <PtButton
          disabled={!shown}
          onClick={() => void commitCrop(null)}
          title={tr("Remove the crop (editor_reset_crop).")}
        >
          {tr("No Crop")}
        </PtButton>
      </div>

      <div className="pt-crop-bottom">
        <PtButton ariaLabel={tr("Refresh preview")} title={tr("Refresh preview")} onClick={refresh}>
          <RefreshIcon size={14} />
        </PtButton>
        <PtButton
          ariaLabel={tr("Auto-contrast (display aid, view only)")}
          title={tr("Auto-contrast (display aid, view only)")}
          aria-pressed={aidAutoContrast}
          onClick={() => setAidAutoContrast((value) => !value)}
        >
          A
        </PtButton>
        <PtButton
          ariaLabel={tr("Contrast boost (display aid, view only)")}
          title={tr("Contrast boost (display aid, view only)")}
          aria-pressed={aidContrast}
          onClick={() => setAidContrast((value) => !value)}
        >
          C
        </PtButton>
        <div className="pt-crop-bottom-spacer" />
        <PtDropdown
          value={zoom}
          options={[
            { value: "fit", label: tr("Fit") },
            { value: "100", label: "100%" },
          ]}
          onChange={(value) => setZoom(value as "fit" | "100")}
          title={tr("Zoom")}
        />
        <PtButton onClick={() => setZoom("fit")} title={tr("Fit")}>
          {tr("Fit")}
        </PtButton>
        <PtButton onClick={() => setZoom("100")} title="100%">
          100%
        </PtButton>
        <span className="pt-crop-ev-label">
          <SunIcon size={14} />
        </span>
        <input
          type="range"
          min={-50}
          max={50}
          value={ev}
          aria-label={tr("View brightness")}
          title={tr("View-only brightness (does not affect the render).")}
          onChange={(event) => setEv(Number(event.target.value))}
        />
        <span className="pt-crop-ev-value">{ev / 10} EV</span>
      </div>
    </div>
  );
}
