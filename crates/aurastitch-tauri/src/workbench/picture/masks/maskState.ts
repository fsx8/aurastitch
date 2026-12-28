/** What the Masks mode is doing. Nothing here is saved; the masks themselves
 * are in the project. */

import { create } from "zustand";

export type MaskPaint = "hide" | "keep" | "erase";
export type MaskTool = "brush" | "fill" | "points";
export type MaskChannel = 0 | 1;

export type MaskState = {
  paint: MaskPaint;
  /** `points` draws the areas without points. */
  tool: MaskTool;
  /** Diameter in pixels of the photo; null: made for the photo. */
  size: number | null;
  /** The diameter while a slider moves. Nothing renders for it. */
  liveSize: number | null;
  hardness: number;
  /** 0 to 1. */
  strength: number;
  tint: number;
  /** The photo that was shown last. */
  photo: number | null;
  /** Whether the finished panorama shows instead of the photo. */
  result: boolean;
  /** The photo whose mask was copied. */
  copied: number | null;
  /** A suggested mask that is only shown yet. */
  suggestion: { photo: number; url: string } | null;
  set: (values: Partial<Omit<MaskState, "set">>) => void;
};

export const useMaskState = create<MaskState>((set) => ({
  paint: "hide",
  tool: "brush",
  size: null,
  liveSize: null,
  hardness: 0.5,
  strength: 1,
  tint: 0.55,
  photo: null,
  result: false,
  copied: null,
  suggestion: null,
  set,
}));

/** The channel and the value that a brush paints. Erasing works on both. */
export function paintOf(
  paint: MaskPaint,
  strength: number,
): { channels: MaskChannel[]; value: number } {
  if (paint === "erase") return { channels: [0, 1], value: 0 };
  return {
    channels: [paint === "hide" ? 0 : 1],
    value: Math.max(1, Math.round(255 * strength)),
  };
}

/** The diameters a brush can have on a photo. */
export function brushSizes(photo: { width: number; height: number }): {
  usual: number;
  largest: number;
} {
  const long = Math.max(photo.width, photo.height);
  const round = (size: number) => Math.max(4, Math.round(size / 10) * 10);
  return { usual: round(long * 0.04), largest: round(long * 0.3) };
}

/** What a key without modifiers does here; null when it does nothing. */
export function maskKey(
  key: string,
  state: Pick<MaskState, "tool" | "size">,
  sizes: { usual: number; largest: number } | null,
): Partial<MaskState> | null {
  const step = (factor: number) => {
    if (!sizes) return null;
    const next = Math.round((state.size ?? sizes.usual) * factor);
    return { size: Math.min(sizes.largest, Math.max(4, next)) };
  };
  switch (key.toLowerCase()) {
    case "r":
      return { paint: "hide", tool: state.tool === "points" ? "brush" : state.tool };
    case "g":
      return { paint: "keep", tool: state.tool === "points" ? "brush" : state.tool };
    case "e":
      return { paint: "erase", tool: state.tool === "points" ? "brush" : state.tool };
    case "d":
      return { tool: "brush" };
    case "f":
      return { tool: state.tool === "fill" ? "brush" : "fill" };
    case "k":
      return step(0.8);
    case "l":
      return step(1.25);
    default:
      return null;
  }
}
