import type { PanobellaProjectV1 } from "../../../app/types";
import { largestSpotOn, usualSpot } from "./spot";

/** The diameters a spot can have in this panorama. */
export function spotSizes(project: PanobellaProjectV1): { usual: number; largest: number } {
  const { editor, seam_constraints: marks } = project;
  const base = { width: editor.output_width, height: editor.output_height };
  const largest = largestSpotOn(base, marks?.canvas_width ?? null);
  return { usual: usualSpot(editor.crop_rect ?? base, largest), largest };
}
