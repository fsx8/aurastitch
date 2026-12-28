/** Whether the photos leave parts of the crop empty. */

import React from "react";
import { coveredCells } from "../stage/cleanCrop";
import type { StageIdle } from "../stage/StageIdle";

export function useCropGaps(idle: StageIdle): boolean {
  const [gaps, setGaps] = React.useState(false);
  React.useEffect(
    () =>
      idle.subscribe((resting) => {
        if (resting.scene.drawable().length === 0 || !resting.sizesKnown) return;
        setGaps(coveredCells(resting.scene, resting.cropOrCanvas, 96, 96).includes(0));
      }),
    [idle],
  );
  return gaps;
}
