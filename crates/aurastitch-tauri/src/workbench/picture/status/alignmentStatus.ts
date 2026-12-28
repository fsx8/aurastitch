/** What the project says about its photos: placed, out of date, left out. */

import type { AuraProjectV1, ProjectStateResponse } from "../../../app/types";

/** Why a photo found no place (backend codes). */
export type UnplacedReason = "no_overlap" | "few_points" | "blurred";

type Photo = AuraProjectV1["images"][number] & { unplaced?: UnplacedReason | null };

export type AlignmentStatus = {
  photos: number;
  included: number;
  /** Included photos that have a position. */
  placed: number;
  /** Photos that alignment could not connect. */
  unplaced: Array<{ id: number; number: number; reason: UnplacedReason }>;
  /** Every included photo has a position, and it belongs to the project as it is. */
  current: boolean;
  stale: boolean;
  errorPx: number | null;
};

const EMPTY: AlignmentStatus = {
  photos: 0,
  included: 0,
  placed: 0,
  unplaced: [],
  current: false,
  stale: false,
  errorPx: null,
};

export function alignmentStatus(state: ProjectStateResponse | null): AlignmentStatus {
  const project = state?.project;
  if (!project) return EMPTY;
  const photos = project.images as Photo[];
  const poses = project.camera_solution?.poses ?? {};
  const included = photos.filter((photo) => photo.enabled);
  const placed = included.filter((photo) => poses[String(photo.id)] !== undefined).length;
  const stale = placed > 0 && (state.solution_stale || placed < included.length);
  const error = project.camera_solution?.mean_reprojection_error_px;
  return {
    photos: photos.length,
    included: included.length,
    placed,
    unplaced: photos.flatMap((photo, index) =>
      photo.unplaced ? [{ id: photo.id, number: index + 1, reason: photo.unplaced }] : [],
    ),
    current: placed > 0 && placed === included.length && !state.solution_stale,
    stale,
    errorPx: typeof error === "number" && Number.isFinite(error) ? error : null,
  };
}
