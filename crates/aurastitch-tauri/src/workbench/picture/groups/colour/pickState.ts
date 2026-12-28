/** The two tools that read a colour from the panorama. Nothing is saved. */

import { create } from "zustand";

/** `sample_pixel_color` */
export type ColourReading = {
  rgb8: [number, number, number];
  rgb_f32: [number, number, number];
  u: number;
  v: number;
  x_base: number;
  y_base: number;
  preview_mode: string;
};

export type PickTool = "grey" | "read";

export const usePickState = create<{
  tool: PickTool | null;
  busy: boolean;
  reading: ColourReading | null;
  setTool: (tool: PickTool | null) => void;
}>((set) => ({
  tool: null,
  busy: false,
  reading: null,
  setTool: (tool) => set({ tool, reading: null }),
}));

/** True when a tool was put away. */
export function endPick(): boolean {
  if (usePickState.getState().tool === null) return false;
  usePickState.getState().setTool(null);
  return true;
}
