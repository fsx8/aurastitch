/** From a pixel of one photo to the same detail in another, through the
 * positions of both. */

import type { SceneImage } from "../../renderer/core/Scene";
import { bearingFromPixel, projectWorldDirToPixel } from "../../renderer/math/lens";
import type { Vec3 } from "../../renderer/math/projections";

type Place = [number, number];

export function photoToWorld(photo: SceneImage, [xPx, yPx]: Place): Vec3 | null {
  const { intrinsics, imgW, imgH, rotWorldFromCam: r } = photo;
  const b = bearingFromPixel({ intrinsics, imgW, imgH, xPx, yPx });
  return (
    b && [
      r[0][0] * b[0] + r[0][1] * b[1] + r[0][2] * b[2],
      r[1][0] * b[0] + r[1][1] * b[1] + r[1][2] * b[2],
      r[2][0] * b[0] + r[2][1] * b[1] + r[2][2] * b[2],
    ]
  );
}

/** Null where the other photo does not show the place. */
export function sameDetail(from: SceneImage, to: SceneImage, at: Place): Place | null {
  const world = photoToWorld(from, at);
  return world && projectWorldDirToPixel({ ...to, wdir: world });
}
