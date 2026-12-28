/**
 * When photos are lined up by themselves, and what cancelling means. No React
 * here: the rules are plain timers and calls, tested with fake timers.
 *
 * - Photos that arrive within `JOIN_MS` of each other are lined up together.
 * - Photos that arrive during a run cancel it; a new run takes all of them.
 * - Any other change of the project during a run cancels it too, because the
 *   backend would throw the result away.
 */

import type { JobSummary } from "../../../app/types";

export const JOIN_MS = 500;

/** `anew` finds all points again. */
export type RunReason = "photos" | "again" | "anew" | "export";

export type RunState = {
  /** `waiting`: more photos may follow. `settling`: the job is done and the
   * new positions are being read. */
  phase: "idle" | "waiting" | "running" | "settling";
  jobId: string | null;
  reason: RunReason;
  /** Why the last run gave no result; null after a good one or a cancel. */
  failure: string | null;
};

export const IDLE_RUN: RunState = Object.freeze({
  phase: "idle",
  jobId: null,
  reason: "photos",
  failure: null,
});

export type AlignRunDeps = {
  /** Starts the job and answers with its id. */
  start: (reason: RunReason) => Promise<string>;
  cancel: (jobId: string) => Promise<unknown>;
  /** Reads the project with the new positions. */
  refresh: () => Promise<unknown>;
  onChange: (state: RunState) => void;
};

export class AlignRun {
  private state: RunState = IDLE_RUN;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** Counts the runs, so answers of an old one are recognised. */
  private turn = 0;
  private waiters: Array<(done: boolean) => void> = [];
  /** Jobs we gave up. Their last news may still say that they run. */
  private readonly dropped = new Set<string>();
  /** Starts without an answer yet; their job may already be in the news. */
  private starting = 0;

  constructor(private readonly deps: AlignRunDeps) {}

  get active(): boolean {
    return this.state.phase !== "idle";
  }

  /** Photos came in; `included` is how many the panorama has now. */
  photosAdded(included: number): void {
    this.stopJob();
    if (included < 2) {
      this.end(false);
      return;
    }
    this.clearTimer();
    this.set({ phase: "waiting", jobId: null, reason: "photos", failure: null });
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.launch("photos");
    }, JOIN_MS);
  }

  /** Lines up now. Resolves to true when the project has the new positions. */
  alignNow(reason: RunReason): Promise<boolean> {
    return new Promise((resolve) => {
      this.waiters.push(resolve);
      if (this.state.phase === "running" || this.state.phase === "settling") return;
      this.clearTimer();
      void this.launch(reason);
    });
  }

  cancel(): void {
    if (!this.active) return;
    this.clearTimer();
    this.stopJob();
    this.end(false);
  }

  /** The project changed by something other than added photos. */
  projectChanged(): void {
    if (this.state.phase === "running" || this.state.phase === "waiting") this.cancel();
  }

  /** News about a job, from an event or a poll. A run that something else
   * started (a menu command, an old panel) is taken over. */
  jobChanged(job: JobSummary): void {
    const live = job.status === "queued" || job.status === "running";
    if (this.dropped.has(job.id)) return;
    if (this.state.phase === "idle" && live) {
      if (this.starting > 0) return;
      this.turn += 1;
      this.set({ phase: "running", jobId: job.id, reason: "again", failure: null });
      return;
    }
    if (this.state.phase !== "running" || job.id !== this.state.jobId || live) return;
    if (job.status === "succeeded") void this.settle();
    else this.end(false, job.status === "failed" ? (job.message ?? "") : null);
  }

  dispose(): void {
    this.clearTimer();
    this.turn += 1;
    this.waiters = [];
  }

  private async launch(reason: RunReason): Promise<void> {
    const turn = ++this.turn;
    this.set({ phase: "running", jobId: null, reason, failure: null });
    this.starting += 1;
    try {
      const jobId = await this.deps.start(reason).finally(() => {
        this.starting -= 1;
      });
      if (turn === this.turn) this.set({ ...this.state, jobId });
      else this.drop(jobId);
    } catch (error) {
      if (turn === this.turn) this.end(false, String(error));
    }
  }

  private async settle(): Promise<void> {
    const turn = this.turn;
    this.set({ ...this.state, phase: "settling" });
    try {
      await this.deps.refresh();
    } catch {
      // The job event brings the project again; the run itself is over.
    }
    if (turn === this.turn) this.end(true);
  }

  private stopJob(): void {
    this.turn += 1;
    const { jobId, phase } = this.state;
    if (jobId && phase === "running") this.drop(jobId);
  }

  private drop(jobId: string): void {
    this.dropped.add(jobId);
    void this.deps.cancel(jobId).catch(() => {});
  }

  private end(done: boolean, failure: string | null = null): void {
    const waiters = this.waiters;
    this.waiters = [];
    this.set({ ...IDLE_RUN, failure });
    for (const resolve of waiters) resolve(done);
  }

  private clearTimer(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  private set(state: RunState): void {
    this.state = state;
    this.deps.onChange(state);
  }
}
