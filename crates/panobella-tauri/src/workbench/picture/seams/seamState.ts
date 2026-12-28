/** What the Seams mode is doing. Nothing here is saved. */

import { create } from "zustand";
import type { Spot } from "./spot";

type SeamState = {
  /** Diameter of the spot in panorama pixels; null: made for the picture. */
  size: number | null;
  /** The diameter while a slider moves. Nothing renders for it. */
  liveSize: number | null;
  /** The spot whose photos are shown. */
  spot: Spot | null;
  open: (spot: Spot) => void;
  /** True when something was open. */
  close: () => boolean;
  setLiveSize: (size: number) => void;
  setSize: (size: number) => void;
};

export const useSeamState = create<SeamState>((set, get) => ({
  size: null,
  liveSize: null,
  spot: null,
  open: (spot) => set({ spot }),
  close: () => {
    const { spot } = get();
    if (spot) set({ spot: null });
    return spot !== null;
  },
  setLiveSize: (liveSize) => set({ liveSize }),
  setSize: (size) => set({ size, liveSize: null }),
}));
