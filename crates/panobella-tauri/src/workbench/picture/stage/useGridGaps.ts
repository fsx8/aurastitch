import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import { appInvoke } from "../../../runtime";
import type { OverlayData } from "../../renderer/PeOverlays";

type Gaps = NonNullable<OverlayData["gridMissing"]>;

const NONE: Gaps = [];

/** Places where a photo is missing in a set that was taken in rows. */
export function useGridGaps(projectState: ProjectStateResponse, wanted: boolean): Gaps {
  const [gaps, setGaps] = React.useState<Gaps>(NONE);
  React.useEffect(() => {
    if (!wanted) return;
    let active = true;
    appInvoke<{
      rows: Array<{ pitch_deg: number; yaw_step_deg: number; missing_yaw_deg: number[] }>;
    }>("grid_inspect", {})
      .then(({ rows }) => {
        if (!active) return;
        setGaps(
          rows.flatMap((row) =>
            row.missing_yaw_deg.map((yawDeg) => ({
              yawDeg,
              pitchDeg: row.pitch_deg,
              yawStepDeg: row.yaw_step_deg,
              pitchStepDeg: Math.max(row.yaw_step_deg, 1),
            })),
          ),
        );
      })
      .catch(() => {
        if (active) setGaps(NONE);
      });
    return () => {
      active = false;
    };
  }, [projectState, wanted]);
  return wanted ? gaps : NONE;
}
