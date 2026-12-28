import React from "react";
import type { ProjectStateResponse } from "../../app/types";
import { appInvoke } from "../../runtime";
import type { RenderExtras } from "../renderer/interop";
import { getPreviewRenderStatus, subscribePreviewRenderStatus } from "./previewRenderStatus";

const finishedPreviews = () => getPreviewRenderStatus().finished;

/**
 * Solved gains and seam map of the latest preview (fallbacks documented in
 * `RenderExtras`). Every finished preview may have solved new ones, so they are
 * read again after each. An answer for a project state that has been replaced
 * in the meantime is dropped and asked for again.
 */
export function useRenderExtras(projectState: ProjectStateResponse | null): RenderExtras | null {
  const [extras, setExtras] = React.useState<RenderExtras | null>(null);
  const finished = React.useSyncExternalStore(
    subscribePreviewRenderStatus,
    finishedPreviews,
    finishedPreviews,
  );
  const latestState = React.useRef(projectState);
  React.useLayoutEffect(() => {
    latestState.current = projectState;
  }, [projectState]);

  React.useEffect(() => {
    let active = true;
    const load = () => {
      const askedFor = latestState.current;
      appInvoke<RenderExtras | null>("editor_get_render_extras")
        .then((value) => {
          if (!active) return;
          if (latestState.current === askedFor) setExtras(value);
          else load();
        })
        .catch(() => {
          // Fallbacks apply (project overrides → 1; footprint seams).
        });
    };
    load();
    return () => {
      active = false;
    };
  }, [finished, projectState?.dirty]);

  return extras;
}
