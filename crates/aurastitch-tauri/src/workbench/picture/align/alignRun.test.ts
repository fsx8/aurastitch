import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { JobSummary } from "../../../app/types";
import { AlignRun, JOIN_MS, type RunState } from "./alignRun";

function job(id: string, status: JobSummary["status"], message = ""): JobSummary {
  return {
    id,
    kind: "align_images",
    status,
    progress: 0,
    started_at: null,
    finished_at: null,
    message,
  };
}

function setup() {
  const states: RunState[] = [];
  let count = 0;
  const deps = {
    start: vi.fn(async () => `job-${++count}`),
    cancel: vi.fn(async () => true),
    refresh: vi.fn(async () => {}),
    onChange: (state: RunState) => states.push(state),
  };
  return { deps, run: new AlignRun(deps), last: () => states[states.length - 1] };
}

describe("AlignRun", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("starts by itself once two photos are there", async () => {
    const { deps, run, last } = setup();
    run.photosAdded(1);
    await vi.advanceTimersByTimeAsync(JOIN_MS * 4);
    expect(deps.start).not.toHaveBeenCalled();
    run.photosAdded(2);
    expect(last().phase).toBe("waiting");
    await vi.advanceTimersByTimeAsync(JOIN_MS);
    expect(deps.start).toHaveBeenCalledTimes(1);
    expect(last()).toMatchObject({ phase: "running", jobId: "job-1" });
  });

  it("takes photos that follow within half a second into the same run", async () => {
    const { deps, run } = setup();
    run.photosAdded(3);
    await vi.advanceTimersByTimeAsync(JOIN_MS - 100);
    run.photosAdded(6);
    await vi.advanceTimersByTimeAsync(JOIN_MS - 100);
    expect(deps.start).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(100);
    expect(deps.start).toHaveBeenCalledTimes(1);
    expect(deps.cancel).not.toHaveBeenCalled();
  });

  it("cancels the run and starts again when photos come later", async () => {
    const { deps, run, last } = setup();
    run.photosAdded(3);
    await vi.advanceTimersByTimeAsync(JOIN_MS);
    run.photosAdded(5);
    expect(deps.cancel).toHaveBeenCalledWith("job-1");
    await vi.advanceTimersByTimeAsync(JOIN_MS);
    expect(deps.start).toHaveBeenCalledTimes(2);
    expect(last().jobId).toBe("job-2");
    // What the first job still says does not matter any more.
    run.jobChanged(job("job-1", "canceled"));
    expect(last()).toMatchObject({ phase: "running", jobId: "job-2" });
  });

  it("reads the project before it is finished", async () => {
    const { deps, run, last } = setup();
    const done = run.alignNow("again");
    await vi.advanceTimersByTimeAsync(0);
    run.jobChanged(job("job-1", "running"));
    run.jobChanged(job("job-1", "succeeded"));
    expect(last().phase).toBe("settling");
    await expect(done).resolves.toBe(true);
    expect(deps.refresh).toHaveBeenCalledTimes(1);
    expect(last().phase).toBe("idle");
  });

  it("goes back to rest on cancel, also before the job has an id", async () => {
    const { deps, run, last } = setup();
    const done = run.alignNow("export");
    run.cancel();
    await expect(done).resolves.toBe(false);
    expect(last()).toMatchObject({ phase: "idle", failure: null });
    await vi.advanceTimersByTimeAsync(0);
    expect(deps.cancel).toHaveBeenCalledWith("job-1");
  });

  it("cancels a waiting run without starting it", async () => {
    const { deps, run } = setup();
    run.photosAdded(4);
    run.cancel();
    await vi.advanceTimersByTimeAsync(JOIN_MS * 2);
    expect(deps.start).not.toHaveBeenCalled();
  });

  it("cancels when the project changes, for example by undo", async () => {
    const { deps, run, last } = setup();
    void run.alignNow("again");
    await vi.advanceTimersByTimeAsync(0);
    run.projectChanged();
    expect(deps.cancel).toHaveBeenCalledWith("job-1");
    expect(last().phase).toBe("idle");
    // The job needs a moment to stop; it must not count as a new run.
    run.jobChanged(job("job-1", "running"));
    expect(last().phase).toBe("idle");
  });

  it("says why a run failed, and takes over a run started elsewhere", async () => {
    const { run, last } = setup();
    run.jobChanged(job("other", "running"));
    expect(last()).toMatchObject({ phase: "running", jobId: "other" });
    run.jobChanged(job("other", "failed", "no matches"));
    expect(last()).toMatchObject({ phase: "idle", failure: "no matches" });
  });
});
