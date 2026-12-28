/** The closer search for one photo that did not connect. The window stays
 * usable meanwhile, so this is no run of the alignment. What it found is kept
 * by file until the photo connects. */

import { create } from "zustand";
import type { CloserSearchResult, JobDetail } from "../../../app/types";
import { appInvoke } from "../../../runtime";

const POLL_MS = 400;

export type SearchOutcome =
  /** It stays loose; `points` were shared with the photo `bestPair` (a file). */
  | { kind: "nothing"; points: number; bestPair: string | null }
  | { kind: "failed"; message: string };

type State = {
  /** The file that is searched for now. */
  path: string | null;
  jobId: string | null;
  outcomes: Record<string, SearchOutcome>;
};

export const useCloserSearch = create<State>(() => ({ path: null, jobId: null, outcomes: {} }));

type Photo = { id: number; image: { path: string } };

/** Resolves when the search is over; true if the photo connected. */
export async function searchCloser(args: {
  photo: Photo;
  photos: readonly Photo[];
  /** Just before the job starts. */
  onStart: () => void;
  /** Reads the project with the new position. */
  onConnected: () => Promise<unknown>;
  /** The project stays as it was. */
  onNothing: () => void;
}): Promise<boolean> {
  const { path } = args.photo.image;
  if (useCloserSearch.getState().path !== null) return false;
  const { [path]: _, ...others } = useCloserSearch.getState().outcomes;
  useCloserSearch.setState({ path, jobId: null, outcomes: others });
  const end = (outcome: SearchOutcome | null) => {
    if (outcome) args.onNothing();
    useCloserSearch.setState((state) => ({
      path: null,
      jobId: null,
      outcomes: outcome ? { ...state.outcomes, [path]: outcome } : state.outcomes,
    }));
  };
  args.onStart();
  try {
    const jobId = await appInvoke<string>("job_start_closer_search", { image_id: args.photo.id });
    useCloserSearch.setState({ jobId });
    for (;;) {
      const detail = await appInvoke<JobDetail | null>("job_get", { job_id: jobId });
      const status = detail?.job.status ?? "failed";
      if (status === "succeeded") {
        const result = JSON.parse(detail?.result_json ?? "{}") as Partial<CloserSearchResult>;
        if (result.connected) {
          await args.onConnected();
          end(null);
          return true;
        }
        const best = args.photos.find((photo) => photo.id === result.best_pair);
        end({ kind: "nothing", points: result.points ?? 0, bestPair: best?.image.path ?? null });
        return false;
      }
      if (status === "canceled") {
        args.onNothing();
        end(null);
        return false;
      }
      if (status === "failed") {
        end({ kind: "failed", message: detail?.job.message ?? "" });
        return false;
      }
      await new Promise((resolve) => setTimeout(resolve, POLL_MS));
    }
  } catch (error) {
    end({ kind: "failed", message: String(error) });
    return false;
  }
}

export function cancelCloserSearch(): void {
  const { jobId } = useCloserSearch.getState();
  if (jobId) void appInvoke("job_cancel", { job_id: jobId }).catch(() => {});
}
