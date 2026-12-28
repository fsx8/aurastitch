/**
 * Matching points for the painted photo set (`pictureScenario.ts`). They come
 * from the real camera poses, so they lie on the same detail in both photos,
 * except for a few that are far off, like the mistakes of a real matcher.
 */

import type { ProjectStateResponse } from "../app/types";
import type { ControlPointV1 } from "../app/types/project";
import type { Scene, SceneImage } from "../workbench/renderer/core/Scene";
import { bearingFromPixel, projectWorldDirToPixel } from "../workbench/renderer/math/lens";
import type { Vec3 } from "../workbench/renderer/math/projections";
import type { MutableProfileData } from "./types";

type Project = ProjectStateResponse["project"];
type Place = [number, number];

/** Pairs, by their place in the list of pairs, that have mistakes. */
const MISTAKES: Record<number, number> = { 1: 3, 4: 2 };

function random(seed: number): () => number {
  let state = seed * 7919 + 13;
  return () => {
    state = (state * 48271) % 2147483647;
    return state / 2147483647;
  };
}

function toWorld(photo: SceneImage, [xPx, yPx]: Place): Vec3 | null {
  const { intrinsics, imgW, imgH, rotWorldFromCam: r } = photo;
  const b = bearingFromPixel({ intrinsics, imgW, imgH, xPx, yPx });
  return b && (r.map((row) => row[0] * b[0] + row[1] * b[1] + row[2] * b[2]) as Vec3);
}
function toPhoto(photo: SceneImage, wdir: Vec3): Place | null {
  return projectWorldDirToPixel({ ...photo, wdir });
}

export function createPicturePoints(args: {
  data: MutableProfileData;
  sceneOf: (project: Project) => Scene;
}) {
  const { data } = args;

  const pointsOf = (a: SceneImage, b: SceneImage, order: number, share = 1): ControlPointV1[] => {
    const next = random(a.id * 200 + b.id + share * 31);
    const points: ControlPointV1[] = [];
    let mistakes = MISTAKES[order] ?? 0;
    for (let i = 0; i < 260 * share; i += 1) {
      const at: Place = [next() * (a.imgW - 1), next() * (a.imgH - 1)];
      const world = toWorld(a, at);
      // Nothing to hold on to in the sky.
      const there = world && world[1] < 0.07 ? toPhoto(b, world) : null;
      if (!there) continue;
      const wrong = mistakes > 0 && points.length % 7 === 3;
      if (wrong) mistakes -= 1;
      const far = wrong ? 15 + next() * 14 : 0.25 + next() ** 2 * 3.6;
      const turn = next() * 2 * Math.PI;
      const round = (value: number) => Math.round(value * 10) / 10;
      points.push({
        id: `auto_${a.id}_${b.id}_${i}`,
        image_i: a.id,
        image_j: b.id,
        point_i: [round(at[0]), round(at[1])],
        point_j: [round(there[0] + Math.cos(turn) * far), round(there[1] + Math.sin(turn) * far)],
        enabled: true,
        weight: null,
      });
    }
    return points;
  };

  /** What the matcher finds in all pairs that share enough. */
  const matched = (project: Project): ControlPointV1[] => {
    const photos = args.sceneOf(project).drawable();
    let order = 0;
    // Large sets share out a similar number of points.
    const share = Math.min(1, 14 / photos.length);
    return photos.flatMap((a, i) =>
      photos.slice(i + 1).flatMap((b) => {
        const points = pointsOf(a, b, order, share);
        if (points.length < 8 * share) return [];
        order += 1;
        return points;
      }),
    );
  };

  const stored = (project: Project): ControlPointV1[] =>
    project.control_points?.version === 1 ? project.control_points.points : [];

  const distances = (project: Project): Array<number | null> => {
    if (!project.camera_solution) return stored(project).map(() => null);
    const scene = args.sceneOf(project);
    const { poses } = project.camera_solution;
    return stored(project).map(({ image_i: i, image_j: j, point_i, point_j }) => {
      const [a, b] = [scene.getImage(i), scene.getImage(j)];
      if (!a || !b || !poses[String(i)] || !poses[String(j)]) return null;
      const world = toWorld(a, point_i as Place);
      const there = world && toPhoto(b, world);
      return there ? Math.hypot(there[0] - point_j[0], there[1] - point_j[1]) : null;
    });
  };

  const meanError = (project: Project): number => {
    const known = distances(project).filter((error) => error !== null);
    return known.length ? known.reduce((sum, error) => sum + error, 0) / known.length : 0;
  };

  const run = (cmd: string, given: Record<string, unknown>): unknown => {
    const { project, undo } = data.state;
    if (cmd === "cp_list") {
      const errors = distances(project);
      return {
        points: stored(project).map((point, index) => ({
          ...point,
          index,
          enabled: point.enabled !== false,
          weight: point.weight ?? 3,
          kind: "normal",
          error_px: errors[index],
        })),
        solution_available: project.camera_solution !== null,
      };
    }
    if (cmd === "cp_assistant_regenerate") {
      const scene = args.sceneOf(project);
      const pairs = given.pairs as Array<{ i: number; j: number }>;
      const more = pairs.flatMap(({ i, j }) =>
        pointsOf(scene.getImage(i)!, scene.getImage(j)!, -1, 0.3),
      );
      const known = new Set(stored(project).map((point) => point.id));
      const fresh = more
        .map((point) => ({ ...point, id: `${point.id}_more` }))
        .filter((point) => !known.has(point.id));
      if (fresh.length === 0) return data.state;
      data.state = {
        ...data.state,
        dirty: true,
        solution_stale: true,
        undo: { ...undo, undo_len: undo.undo_len + 1 },
        project: {
          ...project,
          control_points: { version: 1, points: [...stored(project), ...fresh] },
        },
      };
      return data.state;
    }
    return undefined;
  };

  return { matched, meanError, run };
}
