/** Connects the Picture window to the app: where commands go, when photos are
 * lined up, and what Export does first. The hook runs with either window; it
 * only acts while the Picture window is on. */

import React from "react";
import type { AddPhotosPolicy } from "../../../app/addPhotosPolicy";
import { isAlignJobKind, JOB_KINDS } from "../../../app/jobKinds";
import type { StaleGatePurpose } from "../../../app/StaleSolutionGate";
import { useAppStore, useAppStoreApi } from "../../../app/store";
import type { JobSummary, ProjectStateResponse } from "../../../app/types";
import { noteUndoCounts } from "../../../app/undoGroups";
import { appInvoke } from "../../../runtime";
import type { UiModeTabId } from "../../../uiMode";
import { AlignRun } from "../align/alignRun";
import { usePictureState } from "../pictureState";
import { placeForTab } from "../registry";
import { alignmentStatus } from "../status/alignmentStatus";

const POLL_MS = 400;

/** Changes with every edit, undo or other project, but not with a save. */
function projectKey(state: ProjectStateResponse | null): string {
  if (!state) return "";
  return `${state.undo?.undo_len ?? 0}/${state.undo?.redo_len ?? 0}/${state.project.images.length}`;
}

export function usePictureShell(args: {
  on: boolean;
  setTab: (tab: UiModeTabId) => void;
  refreshProject: () => Promise<void>;
  /** The question of the old window about old positions. */
  oldGateRef: React.RefObject<(purpose: StaleGatePurpose) => Promise<boolean>>;
}) {
  const { on, setTab } = args;
  const store = useAppStoreApi();
  const jobs = useAppStore((state) => state.jobs);
  const projectState = useAppStore((state) => state.projectState);
  const refreshRef = React.useRef(args.refreshProject);
  React.useEffect(() => {
    refreshRef.current = args.refreshProject;
  }, [args.refreshProject]);

  const runRef = React.useRef<AlignRun | null>(null);
  React.useEffect(() => {
    if (!on) return;
    const run = new AlignRun({
      start: (reason) => {
        const { dualFisheye, fisheyeModel } = store.getState();
        return appInvoke<string>("job_start_align", {
          dual_fisheye: dualFisheye,
          fisheye_model: dualFisheye ? fisheyeModel : null,
          ...(reason === "anew" ? { fresh: true } : {}),
        });
      },
      cancel: (jobId) => appInvoke("job_cancel", { job_id: jobId }),
      refresh: () => refreshRef.current(),
      onChange: (state) => usePictureState.setState({ run: state }),
    });
    runRef.current = run;
    return () => {
      run.cancel();
      run.dispose();
      runRef.current = null;
    };
  }, [on, store]);

  React.useEffect(() => {
    if (!on) return;
    for (const job of jobs) {
      // A closer search leaves the window as it is, see `closerSearch.ts`.
      if (isAlignJobKind(job.kind) && job.kind !== JOB_KINDS.closerSearch) {
        runRef.current?.jobChanged(job);
      }
    }
  }, [on, jobs]);

  // Events bring the news; the poll covers a missed one.
  const jobId = usePictureState((state) =>
    state.run.phase === "running" ? state.run.jobId : null,
  );
  React.useEffect(() => {
    if (!on || !jobId) return;
    let stopped = false;
    const timer = window.setInterval(() => {
      appInvoke<JobSummary[]>("jobs_list")
        .then((list) => {
          const job = list.find((candidate) => candidate.id === jobId);
          if (job && !stopped) store.getState().upsertJob(job);
        })
        .catch(() => {});
    }, POLL_MS);
    return () => {
      stopped = true;
      window.clearInterval(timer);
    };
  }, [on, jobId, store]);

  const key = projectKey(projectState);
  const lastKey = React.useRef(key);
  React.useEffect(() => {
    noteUndoCounts(projectState?.undo);
    const before = lastKey.current;
    if (before === key) return;
    lastKey.current = key;
    // The first project of the session interrupts nothing.
    if (on && before !== "") runRef.current?.projectChanged();
  }, [on, key, projectState]);

  const addPolicyRef = React.useRef<AddPhotosPolicy>(null);
  React.useEffect(() => {
    addPolicyRef.current = on
      ? {
          added: (state) => {
            // This change belongs to the run; it must not cancel it.
            lastKey.current = projectKey(state);
            runRef.current?.photosAdded(alignmentStatus(state).included);
          },
        }
      : null;
  }, [on]);

  /** Old positions: Export lines up first, everything else just goes on. */
  const { oldGateRef } = args;
  const gateRef = React.useRef(async (purpose: StaleGatePurpose): Promise<boolean> => {
    if (!runRef.current) return oldGateRef.current(purpose);
    const status = alignmentStatus(store.getState().projectState);
    if (purpose === "preview" || status.current || status.included < 2) return true;
    return runRef.current.alignNow("export");
  });

  /** Opens an old panel by its id where the current window shows it. */
  const openTab = React.useCallback(
    (tab: UiModeTabId) => {
      setTab(tab);
      if (!on) return;
      const place = placeForTab(tab);
      const picture = usePictureState.getState();
      if (place.kind === "group") picture.openGroup(place.id, tab);
      else {
        picture.setMode(place.id);
        if (tab === "mask") picture.setSeamScope("photo");
      }
      if (place.kind === "mode") picture.setLegacyTab(tab);
    },
    [on, setTab],
  );

  /** True when the project has the new positions. */
  const align = React.useCallback(async (): Promise<boolean> => {
    // The change just before belongs to the run; it must not cancel it.
    lastKey.current = projectKey(store.getState().projectState);
    return (await runRef.current?.alignNow("again")) ?? false;
  }, [store]);
  const alignFresh = React.useCallback(() => void runRef.current?.alignNow("anew"), []);
  const cancelAlign = React.useCallback(() => runRef.current?.cancel(), []);

  return { addPolicyRef, gateRef, openTab, align, alignFresh, cancelAlign };
}
