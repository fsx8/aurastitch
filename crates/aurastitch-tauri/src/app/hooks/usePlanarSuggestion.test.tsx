import { act, waitFor } from "@testing-library/react";
import React, { useEffect } from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { renderWithI18n } from "../../test/renderWithI18n";
import { AppStoreProvider, useAppStore, useAppStoreApi, type AppStoreApi } from "../store";
import type { JobDetail, JobSummary, ProjectStateResponse } from "../types";
import { PLANAR_SUGGESTION_WARNING_ID, usePlanarSuggestion } from "./usePlanarSuggestion";

/**
 * PlanarMosaic suggestion: a succeeded align job
 * whose structured result flags the pipeline's poor rotation-only solve must
 * raise the dismissible banner; dismissal persists through the shared
 * `warning_acknowledgements` preference (fingerprinted per solve error), the
 * offered switch applies `project_set_stitch_mode`, and past/boot-snapshot
 * align jobs never raise it.
 */

const invokeCalls: Array<[string, Record<string, unknown> | undefined]> = [];
/** The structured align-job result the mocked `job_get` serves. */
let planarResultSeed: { suggest: boolean; meanErrorPx: number } = {
  suggest: true,
  meanErrorPx: 6.27,
};
const storeRef: { current: AppStoreApi | null } = { current: null };

vi.mock("../../runtime", () => ({
  appInvoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    invokeCalls.push([cmd, args ?? {}]);
    if (cmd === "job_get") {
      const detail: JobDetail = {
        job: { id: String(args?.job_id) } as JobSummary,
        logs: [],
        result_json: JSON.stringify({
          suggest_planar_mosaic: planarResultSeed.suggest,
          mean_reprojection_error_px: planarResultSeed.meanErrorPx,
        }),
      };
      return detail;
    }
    if (cmd === "settings_set_preferences") {
      return { preferences: args?.preferences };
    }
    if (cmd === "project_set_stitch_mode") {
      const prev = storeRef.current?.getState().projectState;
      return {
        ...(prev ?? ({} as ProjectStateResponse)),
        dirty: true,
        project: { ...(prev?.project ?? {}), stitch_mode: args?.stitch_mode },
      } as ProjectStateResponse;
    }
    return null;
  }),
  appListen: vi.fn(async () => async () => {}),
}));

function job(overrides: Partial<JobSummary>): JobSummary {
  return {
    id: "job-align-1",
    kind: "align_images",
    status: "succeeded",
    progress: 1,
    started_at: new Date(Date.now() - 15_000).toISOString(),
    finished_at: new Date().toISOString(),
    message: null,
    ...overrides,
  };
}

type Captured = ReturnType<typeof usePlanarSuggestion>;
const capturedRef: { current: Captured | null } = { current: null };

function Harness() {
  const store = useAppStoreApi();
  // Subscribe like AppShell does — a getState() snapshot here would go stale
  // across preference updates (the dismissal would never hide the banner).
  const prefsDraft = useAppStore((s) => s.prefsDraft);
  const projectState = useAppStore((s) => s.projectState);
  const planar = usePlanarSuggestion({
    prefsDraft,
    projectState,
    setPrefsDraft: store.getState().setPrefsDraft,
    setProjectState: store.getState().setProjectState,
    setError: store.getState().setError,
  });
  // Capture hook output for assertions in an effect (react-hooks/immutability
  // forbids render-phase writes to outer state; the tests waitFor, so the
  // post-commit capture timing is fine).
  useEffect(() => {
    storeRef.current = store;
    capturedRef.current = planar;
  });
  return null;
}

function mountHarness() {
  renderWithI18n(
    <AppStoreProvider>
      <Harness />
    </AppStoreProvider>,
  );
}

async function mountWithJobs(jobs: () => JobSummary[]) {
  mountHarness();
  await waitFor(() => expect(storeRef.current).toBeTruthy());
  // Timestamps are generated AFTER the mount: the hook ignores jobs whose
  // finished_at predates it (boot-snapshot rule under test).
  act(() => {
    storeRef.current!.getState().setJobs(jobs());
  });
}

beforeEach(() => {
  invokeCalls.length = 0;
  planarResultSeed = { suggest: true, meanErrorPx: 6.27 };
  storeRef.current = null;
  capturedRef.current = null;
});

describe("usePlanarSuggestion", () => {
  it("raises the banner from a succeeded align job with the structured flag", async () => {
    await mountWithJobs(() => [job({})]);
    await waitFor(() => expect(capturedRef.current!.suggestion).not.toBeNull());
    expect(capturedRef.current!.suggestion?.meanErrorPx).toBeCloseTo(6.27);
    expect(capturedRef.current!.bannerMessage).toContain("6.3");
    expect(capturedRef.current!.bannerMessage).toContain("PlanarMosaic");
  });

  it("ignores a clean solve and never raises boot-snapshot jobs", async () => {
    planarResultSeed = { suggest: false, meanErrorPx: 1.2 };
    await mountWithJobs(() => [
      job({ id: "job-clean" }),
      // A boot snapshot finished before the mount — never even inspected.
      job({ id: "job-boot", finished_at: new Date(Date.now() - 3_600_000).toISOString() }),
    ]);
    await waitFor(() => {
      const inspected = invokeCalls.filter(([cmd]) => cmd === "job_get");
      return expect(inspected.map(([, args]) => args?.job_id)).toEqual(["job-clean"]);
    });
    expect(capturedRef.current!.suggestion).toBeNull();
  });

  it("dismisses per solve fingerprint and persists the acknowledgement", async () => {
    await mountWithJobs(() => [job({})]);
    await waitFor(() => expect(capturedRef.current!.suggestion).not.toBeNull());

    act(() => {
      capturedRef.current!.dismiss();
    });
    await waitFor(() => expect(capturedRef.current!.suggestion).toBeNull());
    // The dismissal persisted through the shared warning-ack preference,
    // fingerprinted with this solve's mean error.
    const persisted = invokeCalls.find(([cmd]) => cmd === "settings_set_preferences");
    expect(persisted).toBeTruthy();
    const acks = (
      persisted![1]!.preferences as { warning_acknowledgements: Record<string, string> }
    ).warning_acknowledgements;
    expect(acks[PLANAR_SUGGESTION_WARNING_ID]).toBe("px:6.27");
  });

  it("a different solve error re-raises the banner; the same one stays dismissed", async () => {
    await mountWithJobs(() => [job({})]);
    await waitFor(() => expect(capturedRef.current!.suggestion).not.toBeNull());
    act(() => {
      capturedRef.current!.dismiss();
    });
    await waitFor(() => expect(capturedRef.current!.suggestion).toBeNull());

    // A new align with a different error asks again.
    planarResultSeed = { suggest: true, meanErrorPx: 8.4 };
    act(() => {
      storeRef.current!.getState().setJobs([job({ id: "job-align-2" })]);
    });
    await waitFor(() => expect(capturedRef.current!.suggestion).not.toBeNull());
    expect(capturedRef.current!.suggestion?.meanErrorPx).toBeCloseTo(8.4);
  });

  it("switching applies project_set_stitch_mode and resolves the suggestion", async () => {
    await mountWithJobs(() => [job({})]);
    await waitFor(() => expect(capturedRef.current!.suggestion).not.toBeNull());

    await act(async () => {
      await capturedRef.current!.switchToPlanarMosaic();
    });
    const switched = invokeCalls.find(([cmd]) => cmd === "project_set_stitch_mode");
    expect(switched?.[1]).toEqual({ stitch_mode: "planar_mosaic" });
    expect(capturedRef.current!.suggestion).toBeNull();
    // The returned state was applied to the session project.
    expect(storeRef.current!.getState().projectState?.project).toMatchObject({
      stitch_mode: "planar_mosaic",
    });
  });
});
