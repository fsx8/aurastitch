// Synthetic preview, thumbnail, curve and mask images of the browser mock.

import { PROFILE_PREVIEW_PNG_BASE64 } from "./fixtures";
import type { MockMaskState, MutableProfileData } from "./types";

export function createLoadImagePreviewResponse(path: string) {
  const match = path.match(/capture-(\d+)/);
  const index = Number(match?.[1] ?? "1");
  const originalWidth = 8192;
  const originalHeight = index % 3 === 0 ? 5464 : 4096;
  const previewWidth = 2048;
  const previewHeight = Math.max(1024, Math.round((previewWidth / originalWidth) * originalHeight));
  return {
    png_base64: PROFILE_PREVIEW_PNG_BASE64,
    original_width: originalWidth,
    original_height: originalHeight,
    preview_width: previewWidth,
    preview_height: previewHeight,
  };
}

/**
 * Synthetic Detail Viewer sample (browser-mock only): a deterministic 512²
 * "detail patch" with a soft gradient and sample grid, so the Detail Viewer window
 * shows a plausible 1:1 view without the desktop render backend.
 */
/**
 * Synthetic vignetting-curve preview for the Exposure panel (browser-mock
 * only, real browser canvas): dark grid + gently falling violet curve, the
 * panel's plot style. The desktop command renders the actual fitted curve.
 */
export function createVignettingCurvePngBase64(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 480;
  canvas.height = 320;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  ctx.fillStyle = "#161616";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.strokeStyle = "#393939";
  ctx.lineWidth = 1;
  for (let i = 1; i < 8; i += 1) {
    const x = (i * canvas.width) / 8;
    ctx.beginPath();
    ctx.moveTo(x, 0);
    ctx.lineTo(x, canvas.height);
    ctx.stroke();
  }
  for (let i = 1; i < 5; i += 1) {
    const y = (i * canvas.height) / 5;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(canvas.width, y);
    ctx.stroke();
  }
  ctx.strokeStyle = "#c3a4f7";
  ctx.lineWidth = 2;
  ctx.beginPath();
  for (let x = 0; x <= canvas.width; x += 2) {
    const t = x / canvas.width;
    // A slightly falling vignetting fallback curve (1 at center, ~0.94 at
    // the edge) so the top line stays nearly flat.
    const y = canvas.height * (0.12 + 0.78 * (1 - 0.06 * t * t));
    if (x === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  ctx.stroke();
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

export function createMockDetailPngBase64(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 512;
  canvas.height = 512;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const grad = ctx.createLinearGradient(0, 0, canvas.width, canvas.height);
  grad.addColorStop(0, "hsl(210 28% 58%)");
  grad.addColorStop(1, "hsl(30 34% 40%)");
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.strokeStyle = "rgba(255, 255, 255, 0.25)";
  ctx.lineWidth = 1;
  for (let i = 32; i < canvas.width; i += 32) {
    ctx.beginPath();
    ctx.moveTo(i, 0);
    ctx.lineTo(i, canvas.height);
    ctx.moveTo(0, i);
    ctx.lineTo(canvas.width, i);
    ctx.stroke();
  }
  ctx.strokeStyle = "rgba(0, 0, 0, 0.65)";
  ctx.beginPath();
  ctx.moveTo(canvas.width / 2 - 24, canvas.height / 2);
  ctx.lineTo(canvas.width / 2 + 24, canvas.height / 2);
  ctx.moveTo(canvas.width / 2, canvas.height / 2 - 24);
  ctx.lineTo(canvas.width / 2, canvas.height / 2 + 24);
  ctx.stroke();
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

/**
 * Synthetic per-image thumbnail for the Image Parameters panel (browser-mock
 * only, real browser canvas). The warped variant is drawn with transparent
 * margins so the panel's checkerboard backing shows as in the finished output.
 */
export function createMockThumbPngBase64(imageId: number, warped: boolean): string {
  const canvas = document.createElement("canvas");
  canvas.width = 96;
  canvas.height = warped ? 76 : 64;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const hue = (imageId * 37) % 360;
  if (warped) {
    const grad = ctx.createLinearGradient(0, 0, 0, canvas.height);
    grad.addColorStop(0, `hsl(${hue} 35% 62%)`);
    grad.addColorStop(1, `hsl(${hue} 45% 26%)`);
    ctx.fillStyle = grad;
    ctx.save();
    ctx.translate(canvas.width / 2, canvas.height / 2);
    ctx.rotate(((imageId % 5) - 2) * 0.06);
    ctx.fillRect(
      -canvas.width / 2 + 9,
      -canvas.height / 2 + 6,
      canvas.width - 18,
      canvas.height - 12,
    );
    ctx.restore();
  } else {
    ctx.fillStyle = `hsl(${hue} 32% 48%)`;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = `hsl(${hue} 42% 28%)`;
    ctx.fillRect(
      0,
      Math.round(canvas.height * 0.62),
      canvas.width,
      Math.round(canvas.height * 0.38),
    );
  }
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

export function createMaskOverlayResponse() {
  return {
    png_base64: PROFILE_PREVIEW_PNG_BASE64,
  };
}

/** Raster size of the mock's synthesized mask PNGs (small but pixel-assertable;
 * dab coordinates are mapped proportionally from the mock's 8192-wide source
 * images, mirroring the preview-size convention of the other mock PNGs). */
const MOCK_MASK_PNG_WIDTH = 96;
const MOCK_MASK_PNG_HEIGHT = 64;
const MOCK_MASK_SOURCE_WIDTH = 8192;

export function mockMaskStateFor(data: MutableProfileData, imageId: number): MockMaskState {
  const existing = data.masks[imageId];
  if (existing) return existing;
  const created: MockMaskState = { dabs: [], fills: [], loadedPngBase64: null };
  data.masks[imageId] = created;
  return created;
}

/**
 * Synthesize the mock's mask raster for one image (browser-mock only, real
 * browser canvas): recorded fills first, then brush dabs — red channel paints
 * opaque red, green opaque green, value 0 erases (destination-out), dabs use
 * the same hard/soft radial falloff the real backend applies. Deterministic
 * given the recorded strokes; falls back to the static synthetic PNG where
 * Canvas 2D is unavailable (vitest/jsdom), which is still a valid PNG.
 */
export function createMockMaskPngBase64(data: MutableProfileData, imageId: number): string {
  const mask = data.masks[imageId];
  if (!mask || (mask.dabs.length === 0 && mask.fills.length === 0)) {
    return PROFILE_PREVIEW_PNG_BASE64;
  }
  const canvas = document.createElement("canvas");
  canvas.width = MOCK_MASK_PNG_WIDTH;
  canvas.height = MOCK_MASK_PNG_HEIGHT;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const scaleX = MOCK_MASK_PNG_WIDTH / MOCK_MASK_SOURCE_WIDTH;
  const scaleY = MOCK_MASK_PNG_HEIGHT / MOCK_MASK_SOURCE_WIDTH;
  const dabColor = (channel: number) => (channel === 0 ? "#ff0000" : "#00ff00");
  for (const fill of mask.fills) {
    if (fill.value === 0) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      continue;
    }
    ctx.globalCompositeOperation = "source-over";
    ctx.fillStyle = dabColor(fill.channel);
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }
  for (const dab of mask.dabs) {
    const px = dab.x * scaleX;
    const py = dab.y * scaleY;
    const r = Math.max(1, dab.radius * scaleX);
    let color: string;
    if (dab.value === 0) {
      ctx.globalCompositeOperation = "destination-out";
      color = "#000000";
    } else {
      ctx.globalCompositeOperation = "source-over";
      color = dabColor(dab.channel);
    }
    // Hard/soft falloff identical in shape to the stroke-session preview:
    // full opacity inside the hardness plateau, linear to 0 at the rim.
    const hardness = Math.min(1, Math.max(0, dab.hardness));
    const gradient = ctx.createRadialGradient(px, py, r * hardness, px, py, r);
    gradient.addColorStop(0, color);
    gradient.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = gradient;
    ctx.beginPath();
    ctx.arc(px, py, r, 0, Math.PI * 2);
    ctx.fill();
  }
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

/** Per-image `mask_get_overlay`: serve loaded PNG content verbatim, else the
 * synthesized painted raster, else the historical static synthetic overlay
 * (untouched projects keep byte-identical mock responses). */
export function createMaskOverlayResponseFor(
  data: MutableProfileData,
  args: Record<string, unknown>,
) {
  const mask = data.masks[Number(args.image_id ?? 0)];
  const pngBase64 =
    mask?.loadedPngBase64 ?? createMockMaskPngBase64(data, Number(args.image_id ?? 0));
  if (pngBase64 === PROFILE_PREVIEW_PNG_BASE64) return createMaskOverlayResponse();
  return { png_base64: pngBase64 };
}
