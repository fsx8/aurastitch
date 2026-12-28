import { describe, expect, it } from "vite-plus/test";
import { rotationMatrixFromYawPitchRollDeg } from "../math/euler";
import { imageCenterWorld } from "./core/Renderer";
import type { SceneImage } from "./core/Scene";
import { projectWorldDirToPixel } from "./math/lens";

describe("imageCenterWorld", () => {
  it("is the direction that lands in the middle of the photo", () => {
    const image: SceneImage = {
      id: 0,
      rotWorldFromCam: rotationMatrixFromYawPitchRollDeg(35, -12, 4),
      intrinsics: { kind: "pinhole", focalLengthPx: 900 },
      imgW: 1001,
      imgH: 801,
      gainRgb: [1, 1, 1],
      whiteRgb: [1, 1, 1],
      translation: null,
      planeAxis: "z",
      visible: true,
      enabled: true,
      order: 0,
    };
    const pixel = projectWorldDirToPixel({ ...image, wdir: imageCenterWorld(image) });
    expect(pixel?.[0]).toBeCloseTo(500, 6);
    expect(pixel?.[1]).toBeCloseTo(400, 6);
  });
});
