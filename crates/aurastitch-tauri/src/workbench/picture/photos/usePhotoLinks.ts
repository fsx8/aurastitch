import React from "react";
import type { CpListResponse, ProjectStateResponse } from "../../../app/types";
import { appInvoke } from "../../../runtime";

export type PhotoLink = { other: number; points: number; errorPx: number | null };

/** Which photos share matching points, with their number and mean error. */
export function linksOf(list: CpListResponse): Map<number, PhotoLink[]> {
  const pairs = new Map<string, { ids: [number, number]; points: number; errors: number[] }>();
  for (const point of list.points) {
    if (!point.enabled) continue;
    const ids: [number, number] = [
      Math.min(point.image_i, point.image_j),
      Math.max(point.image_i, point.image_j),
    ];
    const key = ids.join();
    const pair = pairs.get(key) ?? { ids, points: 0, errors: [] };
    pair.points += 1;
    if (point.error_px !== null) pair.errors.push(point.error_px);
    pairs.set(key, pair);
  }
  const links = new Map<number, PhotoLink[]>();
  for (const { ids, points, errors } of pairs.values()) {
    const errorPx = errors.length
      ? errors.reduce((sum, error) => sum + error, 0) / errors.length
      : null;
    for (const [id, other] of [ids, [ids[1], ids[0]]]) {
      links.set(id, [...(links.get(id) ?? []), { other, points, errorPx }]);
    }
  }
  for (const list of links.values()) list.sort((a, b) => b.points - a.points || a.other - b.other);
  return links;
}

/** Null until the points are known. */
export function usePhotoLinks(state: ProjectStateResponse): Map<number, PhotoLink[]> | null {
  const [links, setLinks] = React.useState<Map<number, PhotoLink[]> | null>(null);
  const { control_points: points, camera_solution: solution, images } = state.project;
  React.useEffect(() => {
    let active = true;
    appInvoke<CpListResponse>("cp_list", {})
      .then((list) => {
        if (active) setLinks(linksOf(list));
      })
      .catch(() => {
        // Without the list the links stay unsaid.
      });
    return () => {
      active = false;
    };
  }, [points, solution, images]);
  return links;
}
