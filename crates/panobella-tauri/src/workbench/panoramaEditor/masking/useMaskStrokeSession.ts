/**
 * Mask-paint stroke session (per-stroke undo coalescing port): owns the
 * pending-stroke accumulator and the local preview canvas so MaskCanvas stays
 * a thin event router. One pointer drag is one `mask_draw_brush_stroke` IPC
 * commit = one undo entry (mirrors the seam tool's batching; masks were
 * per-dab before — documented UX change). The backend re-checks the dab cap.
 */
import { useRef } from "react";
import { appInvoke } from "../../../app/runtime";
import type { ProjectStateResponse } from "../../../app/types";
import {
  createMaskStrokeAccumulator,
  maskStrokePayload,
  type MaskStrokeAccumulator,
} from "./maskStrokeTool";

export type MaskStrokeDims = { w: number; h: number; pw: number; ph: number };

export function useMaskStrokeSession(deps: {
  imageId: number;
  brushSize: number;
  brushChannel: number;
  brushValue: number;
  brushHardness: number;
  dims: MaskStrokeDims | null;
  previewCanvasRef: React.RefObject<HTMLCanvasElement | null>;
  /** Refreshes the backend mask overlay after a committed stroke. */
  refreshOverlay: () => void;
  onUpdateState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
}) {
  const strokeRef = useRef<MaskStrokeAccumulator | null>(null);

  /** Approximate live feedback while the drag is pending: one dab disc per
   * sample on the local overlay canvas, honoring the brush hardness via the
   * same `softBrushAlpha` profile the backend commits (hardness 1 = the
   * historical hard disc; softer = opaque plateau then linear fade to the
   * rim, drawn as a radial gradient). Erasing (value 0) previews in gray.
   * Cleared on commit so the backend overlay takes over. */
  function drawPreviewDab(cx: number, cy: number) {
    const canvas = deps.previewCanvasRef.current;
    const dims = deps.dims;
    if (!canvas || !dims) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    const sx = dims.pw / Math.max(1, dims.w);
    const px = cx * sx;
    const py = cy * (dims.ph / Math.max(1, dims.h));
    const r = Math.max(1, deps.brushSize * sx);
    const color =
      deps.brushValue === 0 ? "#888888" : deps.brushChannel === 0 ? "#ff0000" : "#00ff00";
    const hardness = Math.min(1, Math.max(0, deps.brushHardness));
    // createRadialGradient interpolates linearly between the inner (plateau)
    // and outer (rim) circles — exactly the softBrushAlpha profile. Inside the
    // plateau the gradient holds the stop-0 color at full alpha; hardness 1
    // degenerates to the solid hard-edged disc.
    const gradient = ctx.createRadialGradient(px, py, r * hardness, px, py, r);
    gradient.addColorStop(0, color);
    gradient.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = gradient;
    ctx.globalAlpha = 0.6;
    ctx.beginPath();
    ctx.arc(px, py, r, 0, Math.PI * 2);
    ctx.fill();
    ctx.globalAlpha = 1.0;
  }

  function clearPreview() {
    const canvas = deps.previewCanvasRef.current;
    if (!canvas) return;
    canvas.getContext("2d")?.clearRect(0, 0, canvas.width, canvas.height);
  }

  function beginStroke(cx: number, cy: number) {
    const accumulator = createMaskStrokeAccumulator({
      imageId: deps.imageId,
      radius: deps.brushSize,
      channel: deps.brushChannel,
      value: deps.brushValue,
      hardness: deps.brushHardness,
    });
    strokeRef.current = accumulator;
    clearPreview();
    accumulator.add(cx, cy, drawPreviewDab);
  }

  function extendStroke(cx: number, cy: number) {
    strokeRef.current?.add(cx, cy, drawPreviewDab);
  }

  /** Commit the pending stroke (one IPC call, one undo entry). A stray
   * pointerup with no drag commits nothing. The stroke ref clears first, so
   * a failed commit still starts the next drag fresh. */
  async function commitPending() {
    const accumulator = strokeRef.current;
    strokeRef.current = null;
    clearPreview();
    const stroke = accumulator?.stroke();
    if (!stroke) return;
    try {
      const nextState = await appInvoke<ProjectStateResponse>(
        "mask_draw_brush_stroke",
        maskStrokePayload(stroke),
      );
      deps.onUpdateState(nextState);
      deps.refreshOverlay();
    } catch (error) {
      deps.onError(String(error));
    }
  }

  /** True while a drag is being accumulated (routes pointermove samples). */
  function hasPending() {
    return strokeRef.current !== null;
  }

  return { beginStroke, extendStroke, commitPending, hasPending };
}
