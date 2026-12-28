import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { pickOpenFile, pickSaveFile } from "../../tauriDialogs";
import { MaskCanvas } from "../panoramaEditor/masking/MaskCanvas";
import { PtNumberField } from "../widgets/PtNumberField";
import { fileNameOf, PtPreviewThumb } from "./PtPreviewThumb";

/**
 * Mask panel in the main window: source-image strip + the shared MaskCanvas /
 * useMaskStrokeSession brush machinery (the PE masking section remains the
 * home of the CP-exclusion and smart-suggestion tools). New affordances over
 * the PE section: the Fill tool (`mask_fill` flood), cross-image copy/paste
 * (`mask_copy`/`mask_paste` over the backend in-memory clipboard) and
 * Load/Save mask PNG (`mask_load_png`/`mask_save_png` over the project's
 * mask-asset sidecars), plus the "Red masks" policy dropdown bound to
 * `photometric.mask_behavior` ("transparent" | "seam_only").
 *
 * Keyboard shortcuts (active while the panel is mounted —
 * PanelHost unmounts inactive panels — and ignored while typing in a field):
 * R red channel, G green channel, E eraser (value 0), D draw (value 255),
 * F toggle the fill tool, K/L brush size down/up through the size set
 * 1/2/5/10/20/50/100.
 */

/** The brush-size set; K/L step through it. */
const BRUSH_SIZES = [1, 2, 5, 10, 20, 50, 100];

export function MaskPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const images = React.useMemo(
    () => projectState?.project.images ?? [],
    [projectState?.project.images],
  );
  const maskBehavior = projectState?.project.photometric?.mask_behavior ?? "transparent";

  const [selectedId, setSelectedId] = React.useState<number | null>(null);
  const [tool, setTool] = React.useState<"brush" | "fill">("brush");
  const [brushChannel, setBrushChannel] = React.useState<0 | 1>(0);
  const [brushValue, setBrushValue] = React.useState(255);
  const [brushSize, setBrushSize] = React.useState(20);
  const [brushHardness, setBrushHardness] = React.useState(0.5);
  const [maskOpacity, setMaskOpacity] = React.useState(0.6);
  /** Locally mirrored backend clipboard state (paste enabling + hint). */
  const [clipboardFromId, setClipboardFromId] = React.useState<number | null>(null);
  /** Bumped after every applied mask mutation so MaskCanvas refetches its
   * overlay (load/clear/fill/paste bypass the stroke session's own refresh;
   * without the bump the committed mask changed but the overlay img stayed
   * stale until the image or opacity changed). */
  const [overlayRefreshTick, setOverlayRefreshTick] = React.useState(0);

  // Keep the selection valid as images come and go (mirrors the seam tool).
  React.useEffect(() => {
    setSelectedId((current) =>
      current !== null && images.some((image) => image.id === current)
        ? current
        : images.length > 0
          ? images[0].id
          : null,
    );
  }, [images]);

  const selectedImage =
    selectedId !== null ? (images.find((image) => image.id === selectedId) ?? null) : null;

  const runMaskAction = React.useCallback(
    async (command: string, payload: Record<string, unknown>): Promise<boolean> => {
      setError(null);
      try {
        const state = await appInvoke<ProjectStateResponse>(command, payload);
        applyProjectState(state);
        if (!state.project.masks) setOverlayRefreshTick((tick) => tick + 1);
        return true;
      } catch (error) {
        setError(String(error));
        return false;
      }
    },
    [applyProjectState, setError],
  );

  const selectChannel = React.useCallback((channel: 0 | 1) => {
    setTool("brush");
    setBrushChannel(channel);
    setBrushValue(255);
  }, []);

  // Panel-scoped shortcuts (see the doc comment).
  React.useEffect(() => {
    const stepSize = (direction: 1 | -1) => {
      setBrushSize((current) => {
        if (direction === 1) {
          return BRUSH_SIZES.find((size) => size > current) ?? current;
        }
        const smaller = BRUSH_SIZES.filter((size) => size < current);
        return smaller.length > 0 ? smaller[smaller.length - 1] : current;
      });
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "SELECT" ||
          target.tagName === "TEXTAREA" ||
          target.isContentEditable)
      ) {
        return;
      }
      switch (event.key.toLowerCase()) {
        case "r":
          selectChannel(0);
          break;
        case "g":
          selectChannel(1);
          break;
        case "e":
          setTool("brush");
          setBrushValue(0);
          break;
        case "d":
          setTool("brush");
          setBrushValue(255);
          break;
        case "f":
          setTool((current) => (current === "fill" ? "brush" : "fill"));
          break;
        case "k":
          stepSize(-1);
          break;
        case "l":
          stepSize(1);
          break;
        default:
          return;
      }
      event.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [selectChannel]);

  if (!projectState || images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }
  const { masks, photometric } = projectState.project;
  const maskAssetPath = masks && (selectedImage ? (masks[selectedImage.id]?.path ?? null) : null);
  const offerSeamFinding =
    (brushChannel === 1 || maskAssetPath) &&
    photometric.seam === "off" &&
    images.filter((image) => image.enabled).length >= 2;

  const onFill = (cx: number, cy: number) => {
    if (selectedId === null) return;
    void runMaskAction("mask_fill", {
      image_id: selectedId,
      cx,
      cy,
      channel: brushChannel,
      value: brushValue,
      // The fill's rim fade reuses the brush Hardness slider (the same
      // plateau-plus-linear profile, anchored to the region boundary).
      hardness: brushHardness,
    });
  };

  const onCopy = async () => {
    if (selectedId === null) return;
    if (await runMaskAction("mask_copy", { source_image_id: selectedId })) {
      setClipboardFromId(selectedId);
    }
  };

  const onPaste = async () => {
    if (selectedId === null) return;
    await runMaskAction("mask_paste", { image_id: selectedId });
  };

  const onLoadPng = async () => {
    if (selectedId === null) return;
    const paths = await pickOpenFile({
      title: tr("Load mask PNG"),
      filters: [{ name: "PNG", extensions: ["png"] }],
    });
    const path = paths[0];
    if (!path) return;
    await runMaskAction("mask_load_png", { image_id: selectedId, path });
  };

  const onSavePng = async () => {
    if (selectedId === null) return;
    const path = await pickSaveFile({
      title: tr("Save mask PNG"),
      defaultPath: `mask_${selectedId}.png`,
      filters: [{ name: "PNG", extensions: ["png"] }],
    });
    if (!path) return;
    // Writes a file and answers with its size, not with the project.
    await appInvoke("mask_save_png", { image_id: selectedId, out_path: path }).catch((error) =>
      setError(String(error)),
    );
  };

  const onSetMaskBehavior = async (behavior: string) => {
    if (!projectState) return;
    await runMaskAction("project_set_photometric", {
      settings: {
        ...projectState.project.photometric,
        mask_behavior: behavior,
      },
    });
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-1 overflow-auto" data-testid="mask-panel">
      <div className="pt-crop-strip shrink-0" data-testid="mask-image-strip">
        {images.map((image) => (
          <button
            key={image.id}
            type="button"
            className={
              selectedId === image.id
                ? "pt-assistant-thumb pt-crop-strip-active"
                : "pt-assistant-thumb"
            }
            onClick={() => setSelectedId(image.id)}
            title={fileNameOf(image.image.path)}
            aria-label={fileNameOf(image.image.path)}
            aria-pressed={selectedId === image.id}
            data-testid={`mask-strip-image-${image.id}`}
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
      {selectedImage && (
        <div className="shrink-0 text-xs" data-testid="mask-selected-filename">
          {fileNameOf(selectedImage.image.path)}
        </div>
      )}

      <div className="flex shrink-0 flex-wrap items-end gap-2">
        <div className="flex flex-wrap gap-2">
          <button
            type="button"
            className={
              brushChannel === 0 && brushValue !== 0
                ? "btn btn-error btn-sm"
                : "btn btn-outline btn-sm"
            }
            aria-pressed={brushChannel === 0 && brushValue !== 0}
            data-testid="mask-channel-red"
            onClick={() => selectChannel(0)}
          >
            {tr("Exclude (Red)")}
          </button>
          <button
            type="button"
            className={
              brushChannel === 1 && brushValue !== 0
                ? "btn btn-success btn-sm"
                : "btn btn-outline btn-sm"
            }
            aria-pressed={brushChannel === 1 && brushValue !== 0}
            data-testid="mask-channel-green"
            onClick={() => selectChannel(1)}
          >
            {tr("Include (Green)")}
          </button>
          <button
            type="button"
            className={brushValue === 0 ? "btn btn-neutral btn-sm" : "btn btn-outline btn-sm"}
            aria-pressed={brushValue === 0}
            data-testid="mask-channel-eraser"
            onClick={() => {
              setTool("brush");
              setBrushValue(0);
            }}
          >
            {tr("Eraser")}
          </button>
          <button
            type="button"
            className={tool === "fill" ? "btn btn-warning btn-sm" : "btn btn-outline btn-sm"}
            aria-pressed={tool === "fill"}
            data-testid="mask-tool-fill"
            title={tr("Fill: click the image to flood the contiguous region under the cursor (F).")}
            onClick={() => setTool((current) => (current === "fill" ? "brush" : "fill"))}
          >
            {tr("Fill")}
          </button>
        </div>

        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">{tr("Size")}</span>
          <select
            className="select select-bordered select-sm mt-1"
            value={brushSize}
            data-testid="mask-brush-size"
            onChange={(event) => setBrushSize(Number(event.target.value))}
          >
            {BRUSH_SIZES.map((size) => (
              <option key={size} value={size}>
                {size}
              </option>
            ))}
          </select>
        </label>

        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <span>{tr("Hardness")}</span>
          <input
            type="range"
            className="range range-primary range-sm w-28"
            min="0"
            max="1"
            step="0.01"
            value={brushHardness}
            aria-label={tr("Brush hardness")}
            onChange={(event) => setBrushHardness(Number(event.target.value))}
          />
        </label>

        <PtNumberField
          label={tr("Value")}
          value={brushValue}
          min={0}
          max={255}
          title={tr("Brush value (0 erases the active channel).")}
          onCommit={(value) => setBrushValue(Math.round(value))}
        />

        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <span>{tr("Overlay Opacity")}</span>
          <input
            type="range"
            className="range range-primary range-sm w-28"
            min="0"
            max="1"
            step="0.01"
            value={maskOpacity}
            aria-label={tr("Overlay opacity")}
            onChange={(event) => setMaskOpacity(Number(event.target.value))}
          />
        </label>

        <label className="form-control">
          <span className="label-text text-base-content/70 text-xs">{tr("Red masks")}</span>
          <select
            className="select select-bordered select-sm mt-1"
            value={maskBehavior === "seam_only" ? "seam_only" : "transparent"}
            data-testid="mask-behavior"
            title={tr(
              "What red mask strokes do at the render: make the area transparent, or only steer the seam.",
            )}
            onChange={(event) => void onSetMaskBehavior(event.target.value)}
          >
            <option value="transparent">{tr("Make transparent")}</option>
            <option value="seam_only">{tr("Only for seam placement")}</option>
          </select>
        </label>
      </div>

      <div className="flex shrink-0 flex-wrap items-center gap-2">
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null}
          data-testid="mask-copy"
          onClick={() => void onCopy()}
        >
          {tr("Copy mask")}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null || clipboardFromId === null}
          title={
            clipboardFromId !== null
              ? tr("Paste the copied mask (from image {id}) onto the selected image.", {
                  id: clipboardFromId,
                })
              : tr("Copy a mask first.")
          }
          data-testid="mask-paste"
          onClick={() => void onPaste()}
        >
          {tr("Paste mask")}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null}
          data-testid="mask-load-png"
          onClick={() => void onLoadPng()}
        >
          {tr("Load PNG")}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null}
          data-testid="mask-save-png"
          onClick={() => void onSavePng()}
        >
          {tr("Save PNG")}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null}
          data-testid="mask-clear"
          onClick={() => void runMaskAction("mask_clear", { image_id: selectedId })}
        >
          {tr("Clear mask")}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          disabled={selectedId === null}
          data-testid="mask-invert-exclude"
          onClick={() => void runMaskAction("mask_invert_exclude", { image_id: selectedId })}
        >
          {tr("Invert Exclude")}
        </button>
        {offerSeamFinding ? (
          <button
            type="button"
            className="btn btn-sm"
            onClick={() =>
              void runMaskAction("project_set_photometric", {
                settings: { ...photometric, seam: "on", seam_mode: "graphcut" },
              })
            }
          >
            {tr("Enable seam finding")}
          </button>
        ) : null}
        <span className="text-base-content/60 text-xs" data-testid="mask-tool-hint">
          {tool === "fill"
            ? tr("Fill tool: click the image to flood the region under the cursor.")
            : clipboardFromId !== null
              ? tr("Mask clipboard: image {id}.", { id: clipboardFromId })
              : tr("Shortcuts: R/G channels, E eraser, D draw, F fill, K/L size.")}
        </span>
      </div>

      {selectedImage ? (
        <MaskCanvas
          fitAvailableSpace
          key={`${selectedImage.id}:${selectedImage.image.path}`}
          imageId={selectedImage.id}
          imagePath={selectedImage.image.path}
          brushSize={brushSize}
          brushHardness={brushHardness}
          brushChannel={brushChannel}
          brushValue={brushValue}
          opacity={maskOpacity}
          maskAssetPath={maskAssetPath}
          fillMode={tool === "fill"}
          overlayRefreshKey={overlayRefreshTick}
          onFill={onFill}
          onUpdateState={applyProjectState}
          onError={setError}
        />
      ) : (
        <div className="pt-panel-empty">{tr("No image selected")}</div>
      )}
    </div>
  );
}
