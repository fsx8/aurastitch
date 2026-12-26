import React from "react";
import { appInvoke, appListen } from "../../runtime";
import { isAlignJobKind, isRenderJobKind } from "../jobKinds";
import type { AppStoreActions } from "../store";
import type { JobDetail, JobEventPayload } from "../types";

type UseJobEventsArgs = {
  selectedJobId: string | null;
  setJobs: AppStoreActions["setJobs"];
  setSelectedJobDetail: (detail: JobDetail | null) => void;
  /** Called when a job mutates backend session state (e.g. align persists its solve). */
  onProjectChanged?: () => void;
};

export function useJobEvents({
  selectedJobId,
  setJobs,
  setSelectedJobDetail,
  onProjectChanged,
}: UseJobEventsArgs) {
  const projectChangedRef = React.useRef(onProjectChanged);
  React.useEffect(() => {
    projectChangedRef.current = onProjectChanged;
  }, [onProjectChanged]);

  React.useEffect(() => {
    let unlisten: null | (() => void) = null;
    // If cleanup runs before appListen resolves, the late-arriving unlisten
    // must still be invoked (otherwise the listener leaks).
    let disposed = false;

    void appListen<JobEventPayload>("aurastitch://job", (event) => {
      const incoming = event.payload.job;
      setJobs((prev) => {
        const idx = prev.findIndex((job) => job.id === incoming.id);
        if (idx === -1) {
          return [incoming, ...prev];
        }
        const next = prev.slice();
        next[idx] = incoming;
        return next;
      });

      // A finished align job persists its camera solution into the session
      // project (backend); pull the updated project so the workflow gates
      // (Refine/Export) open without a manual reload.
      if (isAlignJobKind(incoming.kind) && incoming.status === "succeeded") {
        projectChangedRef.current?.();
      }

      // A finished render job carries the output path in its
      // result_json, and the Create panel's "View…" reads it from
      // `selectedJobDetail` — which only the Batch Stitcher's selection used
      // to populate. Track the newest succeeded render job so "View…" and
      // the last-output line work right after Create without any selection.
      if (isRenderJobKind(incoming.kind) && incoming.status === "succeeded") {
        appInvoke<JobDetail>("job_get", { job_id: incoming.id })
          .then((detail) => {
            if (disposed) return;
            setSelectedJobDetail(detail);
          })
          .catch(() => {});
      }

      if (selectedJobId && incoming.id === selectedJobId) {
        appInvoke<JobDetail>("job_get", { job_id: selectedJobId })
          .then((detail) => setSelectedJobDetail(detail))
          .catch(() => {});
      }
    }).then((dispose) => {
      if (disposed) {
        dispose();
      } else {
        unlisten = dispose;
      }
    });

    return () => {
      disposed = true;
      try {
        unlisten?.();
      } catch {
        // ignore
      }
    };
  }, [selectedJobId, setJobs, setSelectedJobDetail]);
}
