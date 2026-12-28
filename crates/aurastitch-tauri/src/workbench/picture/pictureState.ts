/** What the Picture window shows. Nothing here is saved or undone. The
 * selected photos live in the app store, because the old panels and the menu
 * commands act on the same selection. */

import { create } from "zustand";
import type { CropRect } from "../renderer/PeEngine";
import { IDLE_RUN, type RunState } from "./align/alignRun";

export type PictureMode = "frame" | "photos" | "points" | "seams" | "masks";
export type PictureGroup = "colour" | "blending" | "alignment" | "lens" | "export" | "batch";

export type CropFit = "clean" | "all" | "free";

export type PictureState = {
  mode: PictureMode;
  /** The deeper group that stands in the column, over the mode. */
  group: PictureGroup | null;
  /** Which old panel shows where a mode or group still has several. */
  legacyTab: string | null;
  run: RunState;
  /** The crop that "Clean edges" or "Everything" made. The choice counts only
   * while the project still has exactly that crop. */
  cropFit: { fit: CropFit; crop: CropRect } | null;
  /** Width / height the crop keeps; null for any. */
  cropShape: number | null;
  /** Photos: the table of all photos lies over the stage. */
  allPhotos: boolean;
  /** The pair that Points shows first. */
  pair: [number, number] | null;
  setMode: (mode: PictureMode) => void;
  openGroup: (group: PictureGroup, legacyTab?: string) => void;
  closeGroup: () => void;
  setLegacyTab: (tab: string) => void;
  setCropFit: (value: PictureState["cropFit"]) => void;
  setCropShape: (shape: number | null) => void;
  setAllPhotos: (open: boolean) => void;
  /** Opens Points with these two photos. */
  openPair: (pair: [number, number]) => void;
};

export const usePictureState = create<PictureState>((set) => ({
  mode: "frame",
  group: null,
  legacyTab: null,
  run: IDLE_RUN,
  cropFit: null,
  cropShape: null,
  allPhotos: false,
  pair: null,
  setMode: (mode) => set({ mode, group: null, legacyTab: null, allPhotos: false }),
  setAllPhotos: (allPhotos) => set({ allPhotos }),
  openPair: (pair) => set({ pair, mode: "points", group: null, legacyTab: null }),
  openGroup: (group, legacyTab) => set({ group, legacyTab: legacyTab ?? null }),
  closeGroup: () => set({ group: null, legacyTab: null }),
  setLegacyTab: (legacyTab) => set({ legacyTab }),
  setCropFit: (cropFit) => set({ cropFit }),
  setCropShape: (cropShape) => set({ cropShape }),
}));
