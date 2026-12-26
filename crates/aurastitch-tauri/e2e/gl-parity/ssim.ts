/**
 * SSIM + delta metrics for the GL-parity fixtures.
 *
 * Pure Node-side image math on RGBA buffers (decoded in-page and passed back
 * by pe-gl-parity.spec.ts — no native/image dependencies). Comparison
 * semantics:
 *
 * - SSIM runs on BT.601 luma over 8×8 windows with the standard stabilizers
 *   C1=(0.01·255)², C2=(0.03·255)², averaged over all windows. Grayscale is
 *   the deliberate choice: the gate targets geometric/sampling parity, and
 *   per-channel SSIM would triple the runtime for the same verdict.
 * - `maxChannelDelta` is the max |a−b| over R,G,B (alpha ignored: the engine
 *   preview is fully opaque with black outside the panorama while the GL
 *   canvas leaves those pixels transparent — identical RGB 0 either way).
 */

export type RgbaImage = {
  width: number;
  height: number;
  /** RGBA, 4 bytes per pixel. */
  data: Uint8Array | Uint8ClampedArray;
};

const C1 = (0.01 * 255) * (0.01 * 255);
const C2 = (0.03 * 255) * (0.03 * 255);

/** BT.601 luma in [0, 255]. */
export function toGrayscale(image: RgbaImage): Float64Array {
  const { width, height, data } = image;
  const out = new Float64Array(width * height);
  for (let i = 0, p = 0; i < out.length; i++, p += 4) {
    out[i] = 0.299 * data[p] + 0.587 * data[p + 1] + 0.114 * data[p + 2];
  }
  return out;
}

/**
 * Mean SSIM over 8×8 windows. Images must have identical dimensions.
 * Skips nothing: windows fully outside both images' content are equal-black
 * and score 1, which is the honest verdict for empty canvas regions.
 */
export function ssimGrayscale(a: RgbaImage, b: RgbaImage, windowSize = 8): number {
  if (a.width !== b.width || a.height !== b.height) {
    throw new Error(
      `ssim: dimension mismatch (${a.width}x${a.height} vs ${b.width}x${b.height})`
    );
  }
  const ga = toGrayscale(a);
  const gb = toGrayscale(b);
  const { width, height } = a;
  let total = 0;
  let windows = 0;
  for (let y = 0; y + windowSize <= height; y += windowSize) {
    for (let x = 0; x + windowSize <= width; x += windowSize) {
      let sumA = 0;
      let sumB = 0;
      let sumAA = 0;
      let sumBB = 0;
      let sumAB = 0;
      for (let wy = y; wy < y + windowSize; wy++) {
        const row = wy * width;
        for (let wx = x; wx < x + windowSize; wx++) {
          const va = ga[row + wx];
          const vb = gb[row + wx];
          sumA += va;
          sumB += vb;
          sumAA += va * va;
          sumBB += vb * vb;
          sumAB += va * vb;
        }
      }
      const n = windowSize * windowSize;
      const meanA = sumA / n;
      const meanB = sumB / n;
      const varA = sumAA / n - meanA * meanA;
      const varB = sumBB / n - meanB * meanB;
      const covAB = sumAB / n - meanA * meanB;
      const ssim =
        ((2 * meanA * meanB + C1) * (2 * covAB + C2)) /
        ((meanA * meanA + meanB * meanB + C1) * (varA + varB + C2));
      total += ssim;
      windows += 1;
    }
  }
  if (windows === 0) {
    throw new Error(`ssim: image smaller than one window (${width}x${height})`);
  }
  return total / windows;
}

export type ChannelDelta = {
  /** Max |a−b| over R,G,B and all pixels. */
  max: number;
  /** Mean |a−b| over R,G,B. */
  mean: number;
  /** Pixels where any channel differs by more than `hotThreshold`. */
  hotPixels: number;
  /**
   * 99.9th percentile of the per-pixel max-channel delta (nearest-rank over
   * pixels). Sharp-edge outliers (the engine preview's gamma-space blending
   * vs the renderer's scene-linear path) concentrate in <2% of pixels, so
   * the p99.9 is the stable gate where a raw max is dominated by a handful
   * of marker-shoulder pixels.
   */
  p999: number;
};

/** Per-channel RGB delta metrics (alpha ignored — see module docs). */
export function channelDelta(a: RgbaImage, b: RgbaImage, hotThreshold = 8): ChannelDelta {
  if (a.width !== b.width || a.height !== b.height) {
    throw new Error(
      `channelDelta: dimension mismatch (${a.width}x${a.height} vs ${b.width}x${b.height})`
    );
  }
  let max = 0;
  let sum = 0;
  let hot = 0;
  const perPixelMax = new Float64Array(a.width * a.height);
  const n = a.width * a.height;
  for (let p = 0; p < n; p++) {
    const base = p * 4;
    let pixelMax = 0;
    for (let c = 0; c < 3; c++) {
      const d = Math.abs(a.data[base + c] - b.data[base + c]);
      sum += d;
      if (d > pixelMax) pixelMax = d;
    }
    perPixelMax[p] = pixelMax;
    if (pixelMax > max) max = pixelMax;
    if (pixelMax > hotThreshold) hot += 1;
  }
  perPixelMax.sort();
  const rank = Math.max(0, Math.min(n - 1, Math.ceil(0.999 * n) - 1));
  return { max, mean: sum / (n * 3), hotPixels: hot, p999: perPixelMax[rank] };
}
