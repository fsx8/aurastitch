import React from "react";
import type { PanobellaProjectV1 } from "../../../app/types";
import { appInvoke } from "../../../runtime";

/** The project that a new session starts with. */
export function useProjectDefaults(): PanobellaProjectV1 | null {
  const [defaults, setDefaults] = React.useState<PanobellaProjectV1 | null>(null);
  React.useEffect(() => {
    let active = true;
    appInvoke<PanobellaProjectV1>("project_defaults")
      .then((project) => {
        if (active && project?.photometric) setDefaults(project);
      })
      // Without them the groups work, only the way back is missing.
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);
  return defaults;
}
