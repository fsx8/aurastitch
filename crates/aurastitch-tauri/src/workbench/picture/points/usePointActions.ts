import React from "react";
import { useAppStoreApi } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { rememberUndoGroup } from "../../../app/undoGroups";
import { errorMessage } from "../../../lib/errors";
import { appInvoke } from "../../../runtime";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { MatchPoint } from "./pointList";

type Place = [number, number];

export type PointActions = {
  add: (photos: [number, number], at: [Place, Place]) => Promise<boolean>;
  /** Puts one end of a point somewhere else. It is a point of the user then,
   * which matching never replaces. */
  move: (point: MatchPoint, side: 0 | 1, at: Place) => Promise<boolean>;
  remove: (points: MatchPoint[]) => Promise<boolean>;
  /** Removes points and lines the photos up without them, as one undo step. */
  removeAndAlign: (points: MatchPoint[]) => Promise<void>;
  align: () => Promise<boolean>;
  removeAll: () => Promise<void>;
  /** Looks for more points in these pairs, or everywhere. The number of new
   * ones; null after a failure. */
  find: (pairs: Array<[number, number]>) => Promise<number | null>;
  /** Removes points between photos that are far apart; how many, or null. */
  cleanUp: (strip: number | null, links: number | null) => Promise<number | null>;
};

const countOf = (state: ProjectStateResponse | null) =>
  state?.project.control_points?.points.length ?? 0;

export function usePointActions(
  commits: EditorCommits,
  align: () => Promise<boolean>,
): PointActions {
  const store = useAppStoreApi();
  return React.useMemo(() => {
    const addArgs = (photos: [number, number], at: [Place, Place]) => ({
      image_i: photos[0],
      image_j: photos[1],
      point_i: at[0],
      point_j: at[1],
    });
    const remove: PointActions["remove"] = async (points) =>
      points.length > 0 &&
      (await commits.run("cp_delete_many", { indices: points.map((point) => point.index) })) !==
        null;
    return {
      add: async (photos, at) => (await commits.run("cp_add", addArgs(photos, at))) !== null,
      move: async (point, side, at) => {
        const ends: [Place, Place] = side === 0 ? [at, point.at[1]] : [point.at[0], at];
        const state = await commits.batch([
          ["cp_delete", { cp_index: point.index }],
          ["cp_add", addArgs(point.photos, ends)],
        ]);
        return state !== null;
      },
      remove,
      removeAndAlign: async (points) => {
        const before = store.getState().projectState?.undo;
        if (!(await remove(points)) || !(await align())) return;
        const after = store.getState().projectState?.undo;
        if (before && after) rememberUndoGroup(before, after);
      },
      align,
      removeAll: async () => {
        await commits.run("cp_delete_all", {});
      },
      find: async (pairs) => {
        const before = countOf(store.getState().projectState);
        const state = await commits.run("cp_assistant_regenerate", {
          pairs: pairs.map(([i, j]) => ({ i, j })),
        });
        return state && countOf(state) - before;
      },
      cleanUp: async (strip, links) => {
        const { applyProjectState, setError } = store.getState();
        try {
          const answer = await appInvoke<{ removed: number; state: ProjectStateResponse }>(
            "cp_cleanup_non_adjacent",
            { max_index_distance: strip, max_graph_distance: links },
          );
          applyProjectState(answer.state);
          return answer.removed;
        } catch (error) {
          setError(errorMessage(error));
          return null;
        }
      },
    };
  }, [align, commits, store]);
}
