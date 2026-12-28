import { render, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi } from "vite-plus/test";
import type { JobEventPayload, JobSummary } from "../types";
import { useJobEvents } from "./useJobEvents";

/**
 * Regression test: on the real backend an
 * `optimizer_run` job is asynchronous — the fresh ProjectStateResponse
 * (`solution_stale: false`, new residuals) only reaches the UI through the
 * job-succeeded event → `refreshProject` chain. The browser-mock mutates
 * synchronously and cannot catch this wiring gap, so the event sequence is
 * simulated here against the real hook.
 */

type ListenHandler = (event: { payload: JobEventPayload }) => void;

const listenHandlers: ListenHandler[] = [];

vi.mock("../../runtime", () => ({
  appInvoke: vi.fn(async () => null),
  // Register synchronously so tests can emit right after render flush.
  appListen: vi.fn(async (_event: string, handler: ListenHandler) => {
    listenHandlers.push(handler);
    return async () => {};
  }),
}));

function job(overrides: Partial<JobSummary>): JobSummary {
  return {
    id: "job-opt-1",
    kind: "optimize",
    status: "succeeded",
    progress: 1,
    started_at: "2026-01-01T00:00:00Z",
    finished_at: "2026-01-01T00:00:05Z",
    message: null,
    ...overrides,
  };
}

function Harness(props: { onProjectChanged: () => void }) {
  useJobEvents({
    selectedJobId: null,
    setJobs: vi.fn(),
    setSelectedJobDetail: vi.fn(),
    onProjectChanged: props.onProjectChanged,
  });
  return null;
}

function emit(payload: JobEventPayload) {
  expect(listenHandlers.length).toBeGreaterThan(0);
  for (const handler of listenHandlers) handler({ payload });
}

describe("useJobEvents refresh triggers (real-backend event sequence)", () => {
  it("invokes refreshProject when a succeeded optimize job event arrives", async () => {
    const onProjectChanged = vi.fn();
    render(<Harness onProjectChanged={onProjectChanged} />);
    await waitFor(() => expect(listenHandlers.length).toBeGreaterThan(0));

    emit({ job: job({ kind: "optimize", status: "succeeded" }) });
    expect(onProjectChanged).toHaveBeenCalledTimes(1);
  });

  it("keeps the align trigger and ignores non-solution job kinds", async () => {
    const onProjectChanged = vi.fn();
    render(<Harness onProjectChanged={onProjectChanged} />);
    await waitFor(() => expect(listenHandlers.length).toBeGreaterThan(0));

    emit({ job: job({ kind: "align_images", status: "succeeded" }) });
    expect(onProjectChanged).toHaveBeenCalledTimes(1);

    // A render job persisting no solution must not refresh the project.
    emit({ job: job({ kind: "create_panorama", status: "succeeded" }) });
    expect(onProjectChanged).toHaveBeenCalledTimes(1);

    // A running optimize job has persisted nothing yet.
    emit({ job: job({ kind: "optimize", status: "running" }) });
    expect(onProjectChanged).toHaveBeenCalledTimes(1);
  });
});
