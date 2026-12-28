import { describe, expect, it } from "vite-plus/test";
import {
  appendPlane,
  appendPlaneRegion,
  buildPresetRegion,
  buildRectRegion,
  DEFAULT_PARALLAX_SETTINGS,
  normalizeParallax,
  removePlaneRegion,
} from "./parallax";

describe("parallax helpers", () => {
  it("normalizes missing parallax config", () => {
    expect(normalizeParallax(null)).toEqual(DEFAULT_PARALLAX_SETTINGS);
  });

  it("builds clamped rectangular regions from dialog values", () => {
    expect(buildRectRegion({ u0: 1.4, v0: 0.7, u1: -0.2, v1: 0.1 })).toEqual({
      polygon_uv: [
        [0, 0.1],
        [1, 0.1],
        [1, 0.7],
        [0, 0.7],
      ],
    });
  });

  it("adds a plane and switches parallax mode on", () => {
    expect(appendPlane(DEFAULT_PARALLAX_SETTINGS)).toMatchObject({
      mode: "planes",
      planes: [{ axis: "z", priority: 0, regions: [] }],
    });
  });

  it("appends a region and flips parallax mode on when needed", () => {
    expect(
      appendPlaneRegion(
        {
          ...DEFAULT_PARALLAX_SETTINGS,
          planes: [{ axis: "z", priority: 0, regions: [] }],
        },
        0,
        buildRectRegion({ u0: 0.2, v0: 0.3, u1: 0.8, v1: 0.9 }),
      ),
    ).toMatchObject({
      mode: "planes",
      planes: [
        {
          regions: [
            {
              polygon_uv: [
                [0.2, 0.3],
                [0.8, 0.3],
                [0.8, 0.9],
                [0.2, 0.9],
              ],
            },
          ],
        },
      ],
    });
  });

  it("removes a plane region without touching the remaining regions", () => {
    const regionA = buildPresetRegion("full");
    const regionB = buildPresetRegion("center");
    expect(
      removePlaneRegion(
        {
          ...DEFAULT_PARALLAX_SETTINGS,
          mode: "planes",
          planes: [{ axis: "z", priority: 0, regions: [regionA, regionB] }],
        },
        0,
        0,
      ),
    ).toMatchObject({
      planes: [{ regions: [regionB] }],
    });
  });
});
