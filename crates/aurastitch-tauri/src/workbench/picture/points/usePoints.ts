import React from "react";
import type { CpListResponse, ProjectStateResponse } from "../../../app/types";
import { appInvoke } from "../../../runtime";
import { errorsByPoint, listPoints, type PointErrors, type PointList } from "./pointList";

const NONE: PointErrors = new Map();

/** The points of the project. They change with the project at once; only the
 * distances are asked for, and the known ones stay until the answer is here. */
export function usePoints(
  projectState: ProjectStateResponse | null,
  wanted: boolean,
): PointList | null {
  const [errors, setErrors] = React.useState(NONE);
  const project = projectState?.project ?? null;
  React.useEffect(() => {
    if (!wanted || !project?.control_points) return;
    let active = true;
    appInvoke<CpListResponse>("cp_list", {})
      .then((answer) => {
        if (active) setErrors(errorsByPoint(answer.points));
      })
      // Points without a distance can still be looked at and removed.
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [project, wanted]);
  return React.useMemo(
    () => (project && wanted ? listPoints(project, errors) : null),
    [errors, project, wanted],
  );
}
