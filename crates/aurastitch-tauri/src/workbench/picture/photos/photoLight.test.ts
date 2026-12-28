import { describe, expect, it } from "vite-plus/test";
import { makeState } from "../../../test/appTestHarness";
import { exposureStops, gainsAfter, kelvinOf, warmthOf, whiteBalanceFactors } from "./photoLight";

const project = () => {
  const { project } = makeState([{ path: "/a.jpg" }, { path: "/b.jpg" }]);
  project.photometric = { ...project.photometric, wb_kelvin: 0, wb_tint: 0 };
  return project;
};

describe("light of single photos", () => {
  it("leaves photos without white balance as they were taken", () => {
    expect(whiteBalanceFactors(project()).get(0)).toEqual([1, 1, 1]);
  });

  it("makes a photo warmer with more warmth", () => {
    const warmer = whiteBalanceFactors(project(), new Map([[0, kelvinOf(20)]])).get(0)!;
    expect(warmer[0]).toBeGreaterThan(warmer[2]);
    expect(warmthOf(kelvinOf(20))).toBe(20);
  });

  it("gives the photos of a group one white balance", () => {
    const linked = project();
    for (const image of linked.images) image.wb_group_id = "group 1";
    linked.images[0].wb_kelvin_offset = 1000;
    const factors = whiteBalanceFactors(linked);
    expect(factors.get(0)).toEqual(factors.get(1));
  });

  it("sets the wanted exposure and keeps the other photos", () => {
    const wb = whiteBalanceFactors(project(), new Map([[0, 800]]));
    const now = new Map<number, [number, number, number]>([
      [0, [1.3, 1.2, 1.1]],
      [1, [0.7, 0.7, 0.7]],
    ]);
    const next = gainsAfter(now, wb, wb, new Map([[0, 1.5]]));
    expect(exposureStops(next.get(0)!, wb.get(0)!)).toBeCloseTo(1.5);
    expect(next.get(1)![0]).toBeCloseTo(0.7);
  });
});
