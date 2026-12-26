/**
 * Control-point identity colors shared by the CP editor panel, its
 * point list, the table dock and the PE CP overlay.
 *
 * Every control point chip is tinted so the same point is recognizable
 * across both panes, the list and the table. We derive the tint
 * deterministically from the stable CP identity (pair + per-pair number) so
 * every surface agrees without persistence.
 */

/** The shared chip palette (indexed via `data-cp-idx` in CSS). */
export const CP_PALETTE = [
  "#c8b400", // yellow
  "#2f4fd8", // blue
  "#8b2fc9", // purple
  "#3fa03f", // green
  "#c92f2f", // red
  "#20a0a0", // teal
  "#d8701f", // orange
  "#c92f8b", // pink
  "#5a5a5a", // gray
  "#3f6fc9", // steel blue
  "#7f9f1f", // olive
  "#a05a2f", // brown
];

/** Deterministic palette index for a CP identified by pair + per-pair number. */
export function cpColorIndex(imageI: number, imageJ: number, num: number): number {
  // A cheap deterministic mix (xor-shift of the identity fields); stable
  // across sessions and surfaces.
  let h = (imageI * 73856093) ^ (imageJ * 19349663) ^ (num * 83492791);
  h = Math.imul(h ^ (h >>> 15), 2246822519);
  h = Math.imul(h ^ (h >>> 13), 3266489917);
  return Math.abs(h ^ (h >>> 16)) % CP_PALETTE.length;
}

/** Chip background color for a CP (pair + per-pair number identity). */
export function cpChipColor(imageI: number, imageJ: number, num: number): string {
  return CP_PALETTE[cpColorIndex(imageI, imageJ, num)];
}

/**
 * Per-pair control-point numbering (`Num` restarts at 1 for
 * every image pair — Num 13 can occur under both (4,6) and
 * (2,3)). `keyOf` entries must be grouped by pair upstream.
 */
export function cpPairNumbering(
  entries: Array<{ image_i: number; image_j: number }>
): number[] {
  const counters = new Map<string, number>();
  return entries.map((entry) => {
    const key = `${Math.min(entry.image_i, entry.image_j)}:${Math.max(entry.image_i, entry.image_j)}`;
    const next = (counters.get(key) ?? 0) + 1;
    counters.set(key, next);
    return next;
  });
}
