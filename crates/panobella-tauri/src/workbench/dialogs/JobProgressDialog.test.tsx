import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { JobSummary } from "../../app/types";
import { renderWithI18n } from "../../test/renderWithI18n";
import { JobProgressDialog } from "./JobProgressDialog";

/**
 * Modal progress dialog (replaces the operations tray): auto-opens
 * for fresh align/optimize/create jobs (never for boot-snapshot jobs),
 * Cancel maps to `job_cancel`, Job History… opens the job-history dialog,
 * "Run in Background" dismisses per job, and a failed job closes the modal
 * with the error surfaced. A ticking elapsed readout plus a
 * striped stalled style (last percentage kept as text) while no progress
 * signal arrives.
 */

vi.mock("../../runtime", () => ({
  appInvoke: vi.fn(async () => []),
}));

import { appInvoke } from "../../app/runtime";
const invokeMock = vi.mocked(appInvoke);

function job(overrides: Partial<JobSummary>): JobSummary {
  return {
    id: "job-align-9",
    kind: "align_images",
    status: "running",
    progress: 0.4,
    started_at: new Date().toISOString(),
    finished_at: null,
    message: "Detecting features…",
    ...overrides,
  };
}

/** Test drives: pushes/updates jobs; mirrors the store state under test. */
function StoreProbe() {
  const setJobs = useAppStore((store) => store.setJobs);
  const jobHistoryOpen = useAppStore((store) => store.panobellaDialogsOpen.job_history);
  const error = useAppStore((store) => store.error);
  return (
    <div>
      <button
        onClick={() => setJobs((prev) => [...prev, job({ id: `job-align-${prev.length + 1}` })])}
        data-testid="push-job"
      >
        push
      </button>
      <button
        onClick={() =>
          setJobs((prev) =>
            prev.map((candidate) =>
              candidate.id === "job-align-1"
                ? { ...candidate, status: "failed" as const, message: "solver blew up" }
                : candidate,
            ),
          )
        }
        data-testid="fail-job"
      >
        fail
      </button>
      <button
        onClick={() =>
          setJobs((prev) =>
            prev.map((candidate) =>
              candidate.id === "job-align-1"
                ? { ...candidate, progress: 0.9, message: "Rendering…" }
                : candidate,
            ),
          )
        }
        data-testid="progress-job"
      >
        progress
      </button>
      <span data-testid="job-history-open">{String(jobHistoryOpen)}</span>
      <span data-testid="store-error">{error ?? ""}</span>
    </div>
  );
}

function Harness() {
  return (
    <AppStoreProvider>
      <StoreProbe />
      <JobProgressDialog />
    </AppStoreProvider>
  );
}

describe("JobProgressDialog", () => {
  beforeEach(() => {
    invokeMock.mockClear();
    invokeMock.mockResolvedValue([]);
  });

  it("does not open before a job appears, opens for a fresh progress-kind job", async () => {
    renderWithI18n(<Harness />);
    expect(screen.queryByTestId("job-progress-dialog")).toBeNull();
    fireEvent.click(screen.getByTestId("push-job"));
    await screen.findByTestId("job-progress-dialog");
    expect(screen.getByRole("alertdialog")).toHaveAttribute("aria-label", "Aligning images");
    expect(screen.getByText("Detecting features…")).toBeInTheDocument();
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "40");
  });

  it("Cancel maps to job_cancel; Run in Background dismisses per job", async () => {
    renderWithI18n(<Harness />);
    fireEvent.click(screen.getByTestId("push-job"));
    await screen.findByTestId("job-progress-dialog");

    fireEvent.click(screen.getByRole("button", { name: "Run in Background" }));
    await waitFor(() => expect(screen.queryByTestId("job-progress-dialog")).toBeNull());

    // The dismissal only applies to THAT job — a NEW job re-opens the modal.
    fireEvent.click(screen.getByTestId("push-job"));
    await screen.findByTestId("job-progress-dialog");

    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("job_cancel", { job_id: "job-align-2" }),
    );
  });

  it("Job History… opens the job history dialog and dismisses the modal", async () => {
    renderWithI18n(<Harness />);
    fireEvent.click(screen.getByTestId("push-job"));
    await screen.findByTestId("job-progress-dialog");

    fireEvent.click(screen.getByRole("button", { name: "Job History…" }));

    await waitFor(() => expect(screen.getByTestId("job-history-open")).toHaveTextContent("true"));
    await waitFor(() => expect(screen.queryByTestId("job-progress-dialog")).toBeNull());
    expect(invokeMock).not.toHaveBeenCalledWith("job_cancel", expect.anything());
  });

  it("closes when the tracked job fails and surfaces the error message", async () => {
    renderWithI18n(<Harness />);
    fireEvent.click(screen.getByTestId("push-job"));
    await screen.findByTestId("job-progress-dialog");

    fireEvent.click(screen.getByTestId("fail-job"));

    await waitFor(() => expect(screen.queryByTestId("job-progress-dialog")).toBeNull());
    await waitFor(() =>
      expect(screen.getByTestId("store-error")).toHaveTextContent(/Aligning images failed/),
    );
    expect(screen.getByTestId("store-error")).toHaveTextContent("solver blew up");
  });

  it("does not pop a modal for jobs present in the boot snapshot", () => {
    function BootJobs() {
      const setJobs = useAppStore((store) => store.setJobs);
      React.useEffect(() => {
        // A stale queued align job present at mount (started before the shell
        // mounted) must not raise the modal.
        setJobs([
          job({
            id: "boot-job",
            status: "queued",
            progress: 0,
            started_at: "2026-01-01T00:00:00Z",
          }),
        ]);
      }, [setJobs]);
      return null;
    }
    function BootHarness() {
      return (
        <AppStoreProvider>
          <BootJobs />
          <JobProgressDialog />
        </AppStoreProvider>
      );
    }
    const outer = renderWithI18n(<BootHarness />);
    expect(screen.queryByTestId("job-progress-dialog")).toBeNull();
    outer.unmount();
  });

  it("ticks elapsed time and goes striped (stalled) while no progress signal arrives", async () => {
    vi.useFakeTimers();
    try {
      renderWithI18n(<Harness />);
      fireEvent.click(screen.getByTestId("push-job"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getByTestId("job-progress-dialog")).toBeInTheDocument();
      expect(screen.getByRole("progressbar").className).not.toContain("pt-progress-stalled");
      expect(screen.getByText("40%")).toBeInTheDocument();

      // 6.5 s with no progress event: the elapsed readout ticks ("6 s"), the
      // bar switches to the striped stalled style, and the last percentage
      // stays as text with the "still working" marker.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(6500);
      });
      expect(screen.getByText("6 s")).toBeInTheDocument();
      expect(screen.getByRole("progressbar").className).toContain("pt-progress-stalled");
      expect(screen.getByText("40% · Still working…")).toBeInTheDocument();

      // A progress update resets the stall clock (an effect, so the next
      // tick's re-render reflects it — ≤500 ms in the real app): striped
      // style and marker clear, the new percentage shows.
      fireEvent.click(screen.getByTestId("progress-job"));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(500);
      });
      expect(screen.getByRole("progressbar").className).not.toContain("pt-progress-stalled");
      expect(screen.getByText("90%")).toBeInTheDocument();
      expect(screen.queryByText("40% · Still working…")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });
});
