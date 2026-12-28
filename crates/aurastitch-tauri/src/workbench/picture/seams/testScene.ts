import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import { Scene, type SceneImage } from "../../renderer/core/Scene";

/** Photos in a row, 60 degrees wide, on a cylinder of 12000 x 6000 pixels:
 * a degree is 33 pixels. */
export function sceneOfRow(yaws: number[]): Scene {
  const scene = new Scene();
  scene.view = {
    ...scene.view,
    projection: "cylindrical",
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
