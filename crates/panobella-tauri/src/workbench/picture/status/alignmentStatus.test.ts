import { describe, expect, it } from "vite-plus/test";
import type { ProjectStateResponse } from "../../../app/types";
import { alignmentStatus } from "./alignmentStatus";
import { alignStep } from "./alignSteps";

function project(
  photos: Array<{ enabled?: boolean; placed?: boolean; unplaced?: string }>,
  stale = false,
): ProjectStateResponse {
  return {
    solution_stale: stale,
    project: {
      images: photos.map((photo, id) => ({
        id,
        enabled: photo.enabled ?? true,
        unplaced: photo.unplaced,
      })),
      camera_solution: {
        poses: Object.fromEntries(
          photos.flatMap((photo, id) => (photo.placed === false ? [] : [[String(id), {}]])),
        ),
        mean_reprojection_error_px: 1.5,
      },
    },
  } as unknown as ProjectStateResponse;
}

describe("alignmentStatus", () => {
  it("is current when every included photo has a place", () => {
    expect(alignmentStatus(project([{}, {}, { enabled: false, placed: false }]))).toMatchObject({
      included: 2,
      placed: 2,
      current: true,
      stale: false,
      errorPx: 1.5,
    });
  });

  it("is out of date after a change or with a new photo", () => {
    expect(alignmentStatus(project([{}, {}], true))).toMatchObject({ current: false, stale: true });
    expect(alignmentStatus(project([{}, {}, { placed: false }]))).toMatchObject({
      current: false,
      stale: true,
    });
  });

  it("names the photos that found no place", () => {
    const status = alignmentStatus(
      project([{}, {}, { enabled: false, placed: false, unplaced: "few_points" }]),
    );
    expect(status.unplaced).toEqual([{ id: 2, number: 3, reason: "few_points" }]);
    expect(status.current).toBe(true);
  });

  it("has nothing to say without a project", () => {
    expect(alignmentStatus(null).photos).toBe(0);
  });
});

describe("alignStep", () => {
  it("reads step and count", () => {
    expect(alignStep("detect 3/6")).toEqual({ label: "Looking for details", done: 3, total: 6 });
    expect(alignStep("bundle_adjust")).toEqual({
      label: "Placing photos",
      done: null,
      total: null,
    });
    expect(alignStep("Some other text").label).toBe("Placing photos");
    expect(alignStep(null).label).toBe("Placing photos");
  });
});
