/** Turns the messages of an align job into the words of the progress card. */

import { k } from "../../../i18n";

export type AlignStep = {
  /** Key for `tr`. */
  label: string;
  done: number | null;
  total: number | null;
};

const STEPS: Record<string, string> = {
  load: k("Reading the photos"),
  load_images: k("Reading the photos"),
  detect: k("Looking for details"),
  observations: k("Comparing photos"),
  match: k("Comparing photos"),
  solve: k("Placing photos"),
  bundle_adjust: k("Placing photos"),
  planar_align: k("Placing photos"),
  exposure: k("Matching the light"),
  vignetting: k("Matching the light"),
  localwarp: k("Preparing the picture"),
  deghost: k("Preparing the picture"),
  seam: k("Preparing the picture"),
  render_preview: k("Preparing the picture"),
  planar_render_preview: k("Preparing the picture"),
  done: k("Preparing the picture"),
};

/** `detect 3/6` is step, photos or pairs done, and how many there are. */
export function alignStep(message: string | null | undefined): AlignStep {
  const match = /^([a-z_]+)(?:\s+(\d+)\/(\d+))?$/.exec(message?.trim() ?? "");
  return {
    label: (match && STEPS[match[1]]) || k("Placing photos"),
    done: match?.[2] ? Number(match[2]) : null,
    total: match?.[3] ? Number(match[3]) : null,
  };
}
