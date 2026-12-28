import { describe, expect, it } from "vite-plus/test";
import {
  dabsAlong,
  largestSpot,
  largestSpotOn,
  photoInUse,
  photosAt,
  pictureOf,
  usualSpot,
} from "./spot";
import { sceneOfRow } from "./testScene";

const at = (x: number, y = 3000) => ({ points: [{ x, y }] });

describe("photosAt", () => {
  it("lists the photos that show the spot, the one with it in the middle first", () => {
    const scene = sceneOfRow([-20, 0, 40]);
    expect(photosAt(scene, at(6000), 100)).toEqual([1, 0]);
    expect(photosAt(scene, at(6000 - 20 * 33), 100)).toEqual([0, 1]);
    expect(photosAt(scene, at(100), 100)).toEqual([]);
  });

  it("wants at least half of the spot, and leaves out photos that are off", () => {
    const scene = sceneOfRow([0]);
    const edge = 6000 + 30 * (12000 / 360);
    expect(photosAt(scene, at(edge - 60), 200)).toEqual([0]);
    expect(photosAt(scene, at(edge + 60), 200)).toEqual([]);
    scene.images[0].enabled = false;
    expect(photosAt(scene, at(6000), 200)).toEqual([]);
  });
});

describe("photoInUse", () => {
  it("reads the seams inside the crop", () => {
    const scene = sceneOfRow([-20, 0]);
    scene.cropRect = { x: 4000, y: 2000, width: 4000, height: 2000 };
    scene.seamLabels = { width: 2, height: 1, labels: [0, 1] };
    expect(photoInUse(scene, at(4500))).toBe(0);
    expect(photoInUse(scene, at(7500))).toBe(1);
    expect(photoInUse(scene, at(3000))).toBeNull();
    scene.seamLabels = null;
    expect(photoInUse(scene, at(4500))).toBeNull();
  });
});

describe("the size of a spot", () => {
  it("stays within what the backend takes", () => {
    // 200 megapixels are kept on 16, so a pixel there is 3.5 pixels here.
    const base = { width: 20000, height: 10000 };
    const largest = largestSpot(base);
    expect(largest / 2 / Math.sqrt(200 / 16)).toBeLessThanOrEqual(512);
    expect(largestSpotOn(base, 20000)).toBeLessThanOrEqual(1024);
    expect(largestSpot({ width: 2000, height: 1000 })).toBeLessThanOrEqual(1024);
  });

  it("is about a person tall at first", () => {
    expect(usualSpot({ width: 9000, height: 4000 }, 3000)).toBe(640);
    expect(usualSpot({ width: 9000, height: 4000 }, 500)).toBe(500);
  });
});

describe("a painted line", () => {
  it("leaves no gaps and keeps its ends", () => {
    const points = [
      { x: 0, y: 0 },
      { x: 300, y: 0 },
      { x: 300, y: 10 },
    ];
    const dabs = dabsAlong(points, 30);
    expect(dabs[0]).toEqual(points[0]);
    expect(dabs[dabs.length - 1]).toEqual(points[2]);
    for (let i = 1; i < dabs.length; i += 1) {
      const step = Math.hypot(dabs[i].x - dabs[i - 1].x, dabs[i].y - dabs[i - 1].y);
      expect(step).toBeLessThanOrEqual(20);
    }
  });

  it("never has more dabs than one stroke may have", () => {
    const points = Array.from({ length: 3000 }, (_, i) => ({ x: (i % 2) * 9000, y: i }));
    expect(dabsAlong(points, 2).length).toBeLessThanOrEqual(8192);
  });

  it("has a square picture around it", () => {
    const line = {
      points: [
        { x: 100, y: 50 },
        { x: 300, y: 50 },
      ],
    };
    expect(pictureOf(line, 20)).toEqual({ x: 200, y: 50, radius: 120 });
  });
});
