/**
 * Blend-weight port.
 *
 * `feather_weight` from `crates/aurastitch-core/src/render/warp.rs:836-848`
 * — the per-pixel distance-to-edge soft weight the preview blend uses.
 * The seam-transition weight (`SeamMap::transition_weight`) is applied
 * from the §5.2 seam read in the renderer core, not here (it needs the
 * label texture). Mask-adjusted weights ride in as the mask texture.
 */

/** `feather_weight(img_w, img_h, x, y)` — exact port. */
export function featherWeight(
  imgW: number,
  imgH: number,
  x: number,
  y: number
): number {
  if (imgW === 0 || imgH === 0) return 0;
  const dx = Math.max(0, Math.min(x, imgW - 1 - x));
  const dy = Math.max(0, Math.min(y, imgH - 1 - y));
  const d = Math.min(dx, dy);
  const edge = Math.max(
    1,
    Math.min(32, (Math.max(0, Math.min(imgW, imgH) - 1)) * 0.5)
  );
  return Math.min(1, Math.max(0, d / edge));
}
