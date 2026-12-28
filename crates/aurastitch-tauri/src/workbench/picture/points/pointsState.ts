/** What the Points mode shows. Not saved and never undone. */

import { create } from "zustand";
import type { ProjectStateResponse } from "../../../app/types";
import { usePictureState } from "../pictureState";
import { pairKey } from "./pointList";

type Pair = [number, number];

export type PointsState = {
  /** The two photos that lie side by side; null shows the panorama. */
  pair: Pair | null;
  /** Key of the pair that was open last. */
  last: string | null;
  /** Key of the chosen point. */
  point: string | null;
  /** Chosen in the column, so the photos have to go there. A new object asks
   * again for the same point. */
  shown: { key: string } | null;
  /** The first half of a new point, while the second one is missing. */
  half: boolean;
  /** Pair or point under the pointer in the column. */
  hoverPair: string | null;
  hoverPoint: string | null;
  /** The table of all points lies over the stage. */
  table: boolean;
  /** Brightness of the two photos on screen, in stops. */
  brightness: number;
  openPair: (a: number, b: number, point?: string | null) => void;
  showPoint: (key: string) => void;
  /** Closes the innermost open thing. False when there is none. */
  close: () => boolean;
  set: (change: Partial<Pick<PointsState, "point" | "half" | "table" | "brightness">>) => void;
};

export const usePointsState = create<PointsState>((set, get) => ({
  pair: null,
  last: null,
  point: null,
  shown: null,
  half: false,
  hoverPair: null,
  hoverPoint: null,
  table: false,
  brightness: 0,
  openPair: (a, b, point = null) => {
    if (a === b) return;
    set({
      pair: a < b ? [a, b] : [b, a],
      last: pairKey(a, b),
      point,
      half: false,
      hoverPair: null,
      hoverPoint: null,
    });
  },
  showPoint: (key) => set({ point: key, shown: { key } }),
  close: () => {
    const { half, point, pair, table } = get();
    if (pair && half) set({ half: false });
    else if (pair && point) set({ point: null });
    else if (pair) set({ pair: null, hoverPoint: null });
    else if (table) set({ table: false });
    else return false;
    return true;
  },
  set: (change) => set(change),
}));

type Project = ProjectStateResponse["project"];

/** The photo that a photo most likely overlaps: the one with the most points
 * in common, or else the nearest one in the strip that has a place. */
export function likelyPartner(project: Project, id: number): number | null {
  const common = new Map<number, number>();
  if (project.control_points?.version === 1) {
    for (const { image_i: i, image_j: j } of project.control_points.points) {
      const other = i === id ? j : j === id ? i : null;
      if (other !== null) common.set(other, (common.get(other) ?? 0) + 1);
    }
  }
  const [most] = [...common].sort((a, b) => b[1] - a[1]);
  if (most) return most[0];
  const at = project.images.findIndex((image) => image.id === id);
  const near = project.images
    .map((image, index) => ({ image, far: Math.abs(index - at) }))
    .filter(({ far }) => far > 0)
    .sort((a, b) => Number(b.image.enabled) - Number(a.image.enabled) || a.far - b.far);
  return near[0]?.image.id ?? null;
}

/** Opens the Points mode with these two photos side by side. */
export function showPair(a: number, b: number): void {
  usePictureState.getState().setMode("points");
  usePointsState.getState().openPair(a, b);
}
