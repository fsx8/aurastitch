/** The points of the project as the Points mode shows them, by pair, and the
 * rule for the ones that are too far off. */

import type { ProjectStateResponse } from "../../../app/types";
import type { CpListEntry, ProjectControlPoints } from "../../../app/types/project";
import { cpPairNumbering } from "../../cpColors";

type Project = ProjectStateResponse["project"];
export type PointErrors = ReadonlyMap<string, number | null>;

export type MatchPoint = {
  /** Place in the list of the project; `cp_delete` takes it. */
  index: number;
  /** Stays the same while other points come and go. */
  key: string;
  /** Counts from 1 within the pair. */
  number: number;
  /** Ids of the two photos, the smaller one first, and the place in each. */
  photos: [number, number];
  at: [[number, number], [number, number]];
  /** How far the two places miss each other, in pixels; null: not known. */
  error: number | null;
  used: boolean;
};

export type PhotoPair = {
  key: string;
  photos: [number, number];
  points: MatchPoint[];
  /** Average distance; null: not known. */
  error: number | null;
  /** Fits worse than the others, or has points that are too far off. */
  poor: boolean;
  /** The points that `Remove` takes away here. */
  bad: MatchPoint[];
};

export type PointList = {
  points: MatchPoint[];
  /** Worst first. */
  pairs: PhotoPair[];
  /** Points beyond this many pixels are too far off. */
  limit: number;
  bad: MatchPoint[];
  error: number | null;
};

/** A point is too far off beyond this, or beyond three times the usual. */
const LEAST_LIMIT = 5;
/** So many points stay in every pair, whatever they are like. */
export const KEEP_IN_PAIR = 5;

export const pairKey = (a: number, b: number) => (a < b ? `${a}-${b}` : `${b}-${a}`);

type Ends = Pick<CpListEntry, "image_i" | "image_j"> & { point_i: number[]; point_j: number[] };
const endsKey = (point: Ends) =>
  `${point.image_i}:${point.point_i.join()}:${point.image_j}:${point.point_j.join()}`;

/** The key of a new point; the smaller photo id comes first. */
export function pointKey(photos: [number, number], at: MatchPoint["at"]): string {
  return endsKey({ image_i: photos[0], image_j: photos[1], point_i: at[0], point_j: at[1] });
}

/** What `cp_list` says about distances, by point instead of by place. */
export function errorsByPoint(points: CpListEntry[]): PointErrors {
  return new Map(points.map((point) => [endsKey(point), point.error_px]));
}

/** Points that link more than two photos cannot be edited here. */
export function hasLinkedPoints(points: ProjectControlPoints | null | undefined): boolean {
  return points?.version === 2 && points.points.length > 0;
}

export function listPoints(project: Project, errors: PointErrors): PointList {
  const stored =
    project.control_points?.version === 1 ? project.control_points.points : ([] as never[]);
  const included = new Set(project.images.filter((image) => image.enabled).map(({ id }) => id));
  const numbers = cpPairNumbering(stored);
  const seen = new Map<string, number>();
  const points = stored.map((point, index): MatchPoint => {
    const name = endsKey(point);
    const twins = seen.get(name) ?? 0;
    seen.set(name, twins + 1);
    const turned = point.image_i > point.image_j;
    const ends: MatchPoint["at"] = [
      [point.point_i[0], point.point_i[1]],
      [point.point_j[0], point.point_j[1]],
    ];
    return {
      index,
      key: twins ? `${name}#${twins}` : name,
      number: numbers[index],
      photos: turned ? [point.image_j, point.image_i] : [point.image_i, point.image_j],
      at: turned ? [ends[1], ends[0]] : ends,
      error: errors.get(name) ?? null,
      used: point.enabled !== false && included.has(point.image_i) && included.has(point.image_j),
    };
  });

  const byPair = new Map<string, MatchPoint[]>();
  for (const point of points) {
    const key = pairKey(...point.photos);
    const pair = byPair.get(key);
    if (pair) pair.push(point);
    else byPair.set(key, [point]);
  }
  const known = points.filter(measured).map((point) => point.error);
  const usual = median(known);
  const limit = Math.max(LEAST_LIMIT, 3 * (usual ?? 0));
  const pairs = [...byPair].map(([key, inPair]): PhotoPair => {
    const error = average(inPair.filter(measured).map((point) => point.error));
    const far = tooFar(inPair, limit);
    return {
      key,
      photos: inPair[0].photos,
      points: inPair,
      error,
      poor: far.length > 0 || (error !== null && error > Math.max(3, 2 * (usual ?? 0))),
      bad: far,
    };
  });
  pairs.sort((a, b) => (b.error ?? -1) - (a.error ?? -1) || a.points.length - b.points.length);
  return { points, pairs, limit, bad: pairs.flatMap((pair) => pair.bad), error: average(known) };
}

type Measured = MatchPoint & { error: number };
const measured = (point: MatchPoint): point is Measured => point.used && point.error !== null;

/** The worst points of a pair, but never so many that too few are left. */
function tooFar(inPair: MatchPoint[], limit: number): MatchPoint[] {
  const used = inPair.filter((point) => point.used);
  return used
    .filter(measured)
    .filter((point) => point.error > limit)
    .sort((a, b) => b.error - a.error)
    .slice(0, Math.max(0, used.length - KEEP_IN_PAIR));
}

function median(values: number[]): number | null {
  if (values.length === 0) return null;
  const sorted = [...values].sort((a, b) => a - b);
  const middle = sorted.length >> 1;
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function average(values: number[]): number | null {
  return values.length ? values.reduce((sum, value) => sum + value, 0) / values.length : null;
}
