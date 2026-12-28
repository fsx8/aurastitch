import { describe, expect, it } from "vite-plus/test";
import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import { Scene, type SceneImage } from "../../renderer/core/Scene";
import type { ProjectionId, Vec3 } from "../../renderer/math/projections";
import { cleanCrop, largestOfShape, largestRectangle } from "./cleanCrop";
import { photoBounds, planProjection, turnTo, worldToBase } from "./scenery";

/** Photos in a row, 60 degrees wide, 4000 x 3000 pixels. */
function row(yaws: number[], projection: ProjectionId = "cylindrical"): Scene {
  const scene = new Scene();
  scene.view = {
    ...scene.view,
    projection,
    baseW: 12000,
    baseH: 6000,
    globalRot: rotationMatrixFromYawPitchRollDeg(0, 0, 0),
  };
  scene.images = yaws.map((yaw, id): SceneImage => ({
    id,
    rotWorldFromCam: rotationMatrixFromYawPitchRollDeg(yaw, 0, 0),
    intrinsics: { kind: "pinhole", focalLengthPx: 2000 / Math.tan(Math.PI / 6) },
    imgW: 4000,
    imgH: 3000,
    gainRgb: [1, 1, 1],
    whiteRgb: [1, 1, 1],
    translation: null,
    planeAxis: "z",
    visible: true,
    enabled: true,
    order: id,
  }));
  return scene;
}

describe("photoBounds", () => {
  it("covers the photos and nothing else", () => {
    const bounds = photoBounds(row([-30, 0, 30]))!;
    // 120 of 360 degrees, around the middle.
    expect(bounds.width).toBeCloseTo(4000, -1);
    expect(bounds.x + bounds.width / 2).toBeCloseTo(6000, -1);
  });

  it("is null without photos", () => {
    expect(photoBounds(row([]))).toBeNull();
  });
});

describe("turnTo", () => {
  it("brings the grabbed place under the pointer", () => {
    for (const roll of [0, 12]) {
      const world: Vec3 = [0.3, 0.2, 0.9];
      const ray: Vec3 = [-0.1, 0.35, 0.9];
      const [yaw, pitch] = turnTo(world, ray, roll, 0);
      const g = rotationMatrixFromYawPitchRollDeg(yaw, pitch, roll);
      const turned = g.map((r) => r[0] * world[0] + r[1] * world[1] + r[2] * world[2]);
      const wn = Math.hypot(...world);
      const rn = Math.hypot(...ray);
      for (const i of [0, 1, 2]) expect(turned[i] / wn).toBeCloseTo(ray[i] / rn, 6);
    }
  });
});

describe("planProjection", () => {
  const projections: ProjectionId[] = ["rectilinear", "vedutismo", "cylindrical", "spherical"];

  it("keeps the sharpness in the middle and the photos inside the crop", () => {
    const scene = row([-25, 0, 25]);
    for (const projection of projections) {
      const plan = planProjection(scene, projection);
      const step = 0.001;
      const width = (s: Scene) =>
        worldToBase(s.view, [step, 0, 1])![0] - worldToBase(s.view, [-step, 0, 1])![0];
      expect(width(plan.scene) / width(scene)).toBeCloseTo(1, 1);
      const bounds = photoBounds(plan.scene)!;
      expect(plan.crop.x).toBeLessThanOrEqual(bounds.x);
      expect(plan.crop.x + plan.crop.width).toBeGreaterThanOrEqual(bounds.x + bounds.width - 1);
      expect(plan.crop.x + plan.crop.width).toBeLessThanOrEqual(plan.size.width);
      expect(plan.crop.y + plan.crop.height).toBeLessThanOrEqual(plan.size.height);
    }
  });

  it("stays within the largest canvas the backend takes", () => {
    const scene = row([-25, 0, 25]);
    scene.view.baseW = 65536;
    scene.view.baseH = 32768;
    for (const projection of projections) {
      const { size } = planProjection(scene, projection);
      expect(Math.max(size.width, size.height)).toBeLessThanOrEqual(16384);
    }
  });
});

describe("cleanCrop", () => {
  it("finds the largest full rectangle of a grid", () => {
    const grid = Uint8Array.from([
      ...[0, 1, 1, 1, 0],
      ...[1, 1, 1, 1, 1],
      ...[1, 1, 1, 1, 1],
      ...[0, 0, 1, 1, 0],
    ]);
    expect(largestRectangle(grid, 5, 4)).toEqual({ x: 0, y: 1, width: 5, height: 2 });
    const square = largestOfShape(grid, 5, 4, 1)!;
    expect(square).toEqual({ x: 1, y: 0, width: 3, height: 3 });
    expect(largestRectangle(new Uint8Array(20), 5, 4)).toBeNull();
    expect(largestOfShape(new Uint8Array(20), 5, 4, 1)).toBeNull();
  });

  it("has no empty edge, also with the view turned", () => {
    const scene = row([-25, 0, 25]);
    for (const roll of [0, 8]) {
      scene.view.globalRot = rotationMatrixFromYawPitchRollDeg(5, 3, roll);
      const crop = cleanCrop(scene)!;
      const bounds = photoBounds(scene)!;
      expect(crop.width).toBeGreaterThan(bounds.width * 0.6);
      expect(crop.y).toBeGreaterThan(bounds.y);
      expect(crop.y + crop.height).toBeLessThan(bounds.y + bounds.height);
      const shaped = cleanCrop(scene, 2)!;
      expect(shaped.width / shaped.height).toBeCloseTo(2, 1);
      expect(shaped.width).toBeLessThanOrEqual(crop.width + 1);
    }
  });
});
