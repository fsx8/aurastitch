import React, { useEffect, useRef, useState } from "react";
import { usePreviewUrlSlot } from "../../../app/hooks/usePreviewUrlSlot";
import { appInvoke, appPreviewImage, revokePreviewUrl } from "../../../app/runtime";
import type { ExclusionRectV1, ProjectStateResponse } from "../../../app/types";
import { buildRectFromPoints, toImageCoord } from "./geometry";
import { useMaskStrokeSession } from "./useMaskStrokeSession";

export function MaskCanvas(props: {
  imageId: number;
  imagePath: string;
  /** Fit the raster into the remaining panel area; PE retains its original sizing. */
  fitAvailableSpace?: boolean;
  brushSize: number;
  brushHardness: number;
  brushChannel: number;
  brushValue: number;
  opacity: number;
  suggestOverlayUrl?: string | null;
  showSuggestion?: boolean;
  /** Native masks have content-addressed asset paths. Null denotes an empty mask. */
  maskAssetPath?: string | null;
  /** Bump to refetch the overlay after mask mutations that bypass the stroke
   * session (load/clear/fill/paste); the stroke path refreshes on commit. */
  overlayRefreshKey?: number;
  /** Fill tool: when armed, a plain click floods the region under
   * the cursor through `onFill` (backend `mask_fill`, one undo entry) instead
   * of starting a brush stroke. */
  fillMode?: boolean;
  onFill?: (cx: number, cy: number) => void;
  cpExcludeFromMaskRed?: boolean;
  cpMaskRedThreshold?: number;
  cpExclusionRects?: ExclusionRectV1[];
  onUpdateState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const { url: baseUrl, assign: assignBaseUrl } = usePreviewUrlSlot();
  const { url: overlayUrl, assign: assignOverlayUrl } = usePreviewUrlSlot();
  const [dims, setDims] = useState<{ w: number; h: number; pw: number; ph: number } | null>(null);
  const [committedStroke, setCommittedStroke] = useState(0);
  const canvasRef = React.useRef<HTMLCanvasElement>(null);
  const rectStartRef = React.useRef<{ x: number; y: number } | null>(null);
  const [rectPreview, setRectPreview] = useState<ExclusionRectV1 | null>(null);
  const previewCanvasRef = useRef<HTMLCanvasElement>(null);
  const {
    imageId,
    imagePath,
    brushSize,
    brushHardness,
    brushChannel,
    brushValue,
    opacity,
    cpExclusionRects,
    onUpdateState,
    onError,
  } = props;

  useEffect(() => {
    let current = true;
    appPreviewImage<{
      original_width: number;
      original_height: number;
      preview_width: number;
      preview_height: number;
    }>("load_image_preview", { path: imagePath, max_dimension: 2048 })
      .then((preview) => {
        if (!current) {
          revokePreviewUrl(preview.url);
          return;
        }
        assignBaseUrl(preview.url);
        setDims({
          w: preview.original_width,
          h: preview.original_height,
          pw: preview.preview_width,
          ph: preview.preview_height,
        });
      })
      .catch((error) => {
        if (current) onError(String(error));
      });
    return () => {
      current = false;
    };
  }, [assignBaseUrl, imagePath, onError]);

  useEffect(() => {
    let current = true;
    appPreviewImage("mask_get_overlay", { image_id: imageId, opacity })
      .then((overlay) => {
        if (current) assignOverlayUrl(overlay.url);
        else revokePreviewUrl(overlay.url);
      })
      .catch((error) => {
        if (current) onError(String(error));
      });
    return () => {
      current = false;
    };
  }, [
    assignOverlayUrl,
    committedStroke,
    imageId,
    onError,
    opacity,
    props.maskAssetPath,
    props.overlayRefreshKey,
  ]);

  function eventToImageCoord(event: { clientX: number; clientY: number }) {
    if (!dims) return null;
    const canvas = canvasRef.current;
    if (!canvas) return null;
    const rect = canvas.getBoundingClientRect();

    return toImageCoord({
      clientX: event.clientX,
      clientY: event.clientY,
      rectLeft: rect.left,
      rectTop: rect.top,
      rectWidth: rect.width,
      rectHeight: rect.height,
      imageWidth: dims.w,
      imageHeight: dims.h,
    });
  }

  const strokeSession = useMaskStrokeSession({
    imageId,
    brushSize,
    brushChannel,
    brushValue,
    brushHardness,
    dims,
    previewCanvasRef,
    refreshOverlay: () => {
      if (props.maskAssetPath === undefined) setCommittedStroke((count) => count + 1);
    },
    onUpdateState,
    onError,
  });

  async function finishRectDrag(currentX: number, currentY: number) {
    const start = rectStartRef.current;
    if (!start) return;
    rectStartRef.current = null;
    setRectPreview(null);

    const nextRects = [
      ...(cpExclusionRects ?? []),
      buildRectFromPoints(start, { x: currentX, y: currentY }),
    ];
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_cp_exclusion_rects", {
        image_id: imageId,
        rects: nextRects,
      });
      onUpdateState(nextState);
    } catch (error) {
      onError(String(error));
    }
  }

  async function handleMouseDown(event: React.MouseEvent) {
    if (!dims || event.button !== 0) return;
    const coord = eventToImageCoord(event);
    if (!coord) return;
    if (props.fillMode && props.onFill) {
      props.onFill(coord.cx, coord.cy);
      return;
    }
    if (event.shiftKey) {
      rectStartRef.current = { x: coord.cx, y: coord.cy };
      setRectPreview({ x: coord.cx, y: coord.cy, w: 1, h: 1 });
      return;
    }
    strokeSession.beginStroke(coord.cx, coord.cy);
  }

  async function handleMouseMove(event: React.MouseEvent) {
    if (!dims) return;
    if (rectStartRef.current) {
      if (event.buttons !== 1) return;
      const coord = eventToImageCoord(event);
      if (!coord) return;
      setRectPreview(buildRectFromPoints(rectStartRef.current, { x: coord.cx, y: coord.cy }));
      return;
    }
    if (strokeSession.hasPending()) {
      const coord = eventToImageCoord(event);
      if (!coord) return;
      strokeSession.extendStroke(coord.cx, coord.cy);
      return;
    }
    // Fill mode paints on click only — no drag-to-paint.
    if (props.fillMode && props.onFill) return;
    if (event.buttons !== 1 || event.shiftKey) return;
    const coord = eventToImageCoord(event);
    if (!coord) return;
    strokeSession.beginStroke(coord.cx, coord.cy);
  }

  async function handleMouseUp(event: React.MouseEvent) {
    if (strokeSession.hasPending()) {
      const coord = eventToImageCoord(event);
      if (coord) strokeSession.extendStroke(coord.cx, coord.cy);
      await strokeSession.commitPending();
      return;
    }
    if (!dims || !rectStartRef.current) return;
    const coord = eventToImageCoord(event);
    if (!coord) return;
    await finishRectDrag(coord.cx, coord.cy);
  }

  async function handleTouch(event: React.TouchEvent) {
    if (!dims || rectStartRef.current) return;
    const touch = event.touches[0];
    if (!touch) return;
    const coord = eventToImageCoord({ clientX: touch.clientX, clientY: touch.clientY });
    if (!coord) return;
    if (event.type === "touchstart") {
      if (props.fillMode && props.onFill) {
        props.onFill(coord.cx, coord.cy);
        return;
      }
      strokeSession.beginStroke(coord.cx, coord.cy);
    } else if (strokeSession.hasPending()) {
      strokeSession.extendStroke(coord.cx, coord.cy);
    }
  }

  async function handleTouchEnd() {
    if (strokeSession.hasPending()) {
      await strokeSession.commitPending();
    }
  }

  if (!baseUrl || !dims) {
    return (
      <div className="text-base-content/60 flex h-[25rem] items-center justify-center text-sm">
        Loading image...
      </div>
    );
  }

  const overlayImage =
    props.showSuggestion && props.suggestOverlayUrl ? props.suggestOverlayUrl : overlayUrl;
  const rects = props.cpExclusionRects ?? [];
  const showCpOverlay = !!props.cpExcludeFromMaskRed || rects.length > 0 || rectPreview !== null;

  const surface = (
    <div
      data-testid="mask-canvas-surface"
      className="relative cursor-crosshair touch-none select-none"
      onMouseDown={(e) => void handleMouseDown(e)}
      onMouseMove={(e) => void handleMouseMove(e)}
      onMouseUp={(e) => void handleMouseUp(e)}
      onMouseLeave={() => {
        if (strokeSession.hasPending()) void strokeSession.commitPending();
        rectStartRef.current = null;
        setRectPreview(null);
      }}
      onTouchStart={(e) => void handleTouch(e)}
      onTouchMove={(e) => void handleTouch(e)}
      onTouchEnd={() => void handleTouchEnd()}
    >
      <img
        src={baseUrl}
        alt="source"
        width={dims.pw}
        height={dims.ph}
        className="pt-mask-raster pointer-events-none block h-auto w-full"
      />
      <canvas
        ref={previewCanvasRef}
        width={dims.pw}
        height={dims.ph}
        data-testid="mask-stroke-preview"
        className="pointer-events-none absolute top-0 left-0 h-auto w-full"
      />
      {overlayImage ? (
        <img
          src={overlayImage}
          alt="mask-overlay"
          className="pointer-events-none absolute top-0 left-0 h-auto w-full"
        />
      ) : null}

      {showCpOverlay ? (
        <>
          <svg
            aria-label="cp-exclusion-overlay"
            width="100%"
            height="100%"
            viewBox={`0 0 ${dims.w} ${dims.h}`}
            preserveAspectRatio="none"
            className="pointer-events-none absolute top-0 left-0"
          >
            {rects.map((rect, index) => (
              <rect
                key={index}
                x={rect.x}
                y={rect.y}
                width={rect.w}
                height={rect.h}
                fill="rgba(255, 102, 0, 0.08)"
                stroke="rgba(255, 102, 0, 0.95)"
                strokeWidth={2}
                strokeDasharray="6 6"
              />
            ))}
            {rectPreview ? (
              <rect
                x={rectPreview.x}
                y={rectPreview.y}
                width={rectPreview.w}
                height={rectPreview.h}
                fill="rgba(255, 102, 0, 0.06)"
                stroke="rgba(255, 102, 0, 1.0)"
                strokeWidth={2}
              />
            ) : null}
          </svg>
          <div className="rounded-box border-base-300 bg-base-100/90 text-base-content pointer-events-none absolute top-2.5 left-2.5 border px-3 py-2 text-xs shadow">
            <div className="font-semibold">CP Exclusion</div>
            <div className="text-base-content/70 mt-1">
              {props.cpExcludeFromMaskRed
                ? `Mask Red enabled (thr ${props.cpMaskRedThreshold ?? 128})`
                : "Mask Red disabled"}
              {rects.length > 0 ? `; rects: ${rects.length}` : ""}
            </div>
          </div>
        </>
      ) : null}
      <canvas
        ref={canvasRef}
        width={dims.pw}
        height={dims.ph}
        className="absolute top-0 left-0 h-auto w-full opacity-0"
      />
    </div>
  );
  return props.fitAvailableSpace ? (
    <div className="pt-mask-fit" data-testid="mask-canvas-fit">
      {surface}
    </div>
  ) : (
    surface
  );
}
