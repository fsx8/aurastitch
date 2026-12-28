import React from "react";
import type { AuraProjectV1 } from "../../../app/types";
import { appInvoke } from "../../../runtime";

/** The project that a new session starts with. */
export function useProjectDefaults(): AuraProjectV1 | null {
  const [defaults, setDefaults] = React.useState<AuraProjectV1 | null>(null);
  React.useEffect(() => {
    let active = true;
    appInvoke<AuraProjectV1>("project_defaults")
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
