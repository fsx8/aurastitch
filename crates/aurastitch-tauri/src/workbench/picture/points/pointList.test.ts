import { describe, expect, it } from "vite-plus/test";
import type { ProjectStateResponse } from "../../../app/types";
import { errorsByPoint, KEEP_IN_PAIR, listPoints } from "./pointList";

type Given = [photos: [number, number], errors: Array<number | null>];

function listOf(given: Given[], leftOut: number[] = []) {
  const points = given.flatMap(([[i, j], errors]) =>
    errors.map((error, n) => ({
      image_i: i,
      image_j: j,
      point_i: [n, i] as [number, number],
      point_j: [n, j + 100] as [number, number],
      error_px: error,
    })),
  );
  const errors = errorsByPoint(
    points.map((point, index) => ({ ...point, index, enabled: true, weight: 3, kind: "normal" })),
  );
  const project = {
    images: [0, 1, 2, 3].map((id) => ({ id, enabled: !leftOut.includes(id) })),
    control_points: { version: 1, points },
  } as unknown as ProjectStateResponse["project"];
  return listPoints(project, errors);
}
const some = (count: number, error: number) => Array.from({ length: count }, () => error);

describe("points that are too far off", () => {
  it("are those beyond three times the median", () => {
    const list = listOf([
      [
        [0, 1],
        [...some(20, 3), 8.9, 9.1, 30],
      ],
    ]);
    expect(list.limit).toBe(9);
    expect(list.bad.map((point) => point.error)).toEqual([30, 9.1]);
  });

  it("are never closer than 5 pixels", () => {
    const list = listOf([
      [
        [0, 1],
        [...some(20, 0.4), 4.9, 5.1],
      ],
    ]);
    expect(list.limit).toBe(5);
    expect(list.bad.map((point) => point.error)).toEqual([5.1]);
  });

  it("are measured against all pairs, so a bad pair stands out", () => {
    const list = listOf([
      [[0, 1], some(40, 1)],
      [[1, 2], some(12, 20)],
    ]);
    expect(list.pairs[0].key).toBe("1-2");
    expect(list.pairs[0].poor).toBe(true);
    expect(list.pairs[1].poor).toBe(false);
    expect(list.bad).toHaveLength(12 - KEEP_IN_PAIR);
  });

  it("stay where a pair would keep fewer than five", () => {
    const list = listOf([
      [[0, 1], some(40, 1)],
      [
        [1, 2],
        [1, 1, 1, 1, 40, 60],
      ],
      [
        [2, 3],
        [1, 1, 1, 50, 60],
      ],
    ]);
    // The worst one goes first.
    expect(list.bad.map((point) => point.error)).toEqual([60]);
  });

  it("count neither photos that are left out nor unknown distances", () => {
    const list = listOf(
      [
        [
          [0, 1],
          [...some(10, 1), 40, null],
        ],
        [[1, 2], some(10, 90)],
      ],
      [2],
    );
    expect(list.bad.map((point) => point.error)).toEqual([40]);
    expect(list.pairs.find((pair) => pair.key === "1-2")?.error).toBeNull();
  });
});

it("puts the photos of a pair in one order, whichever way a point was stored", () => {
  const list = listOf([
    [
      [2, 1],
      [1, 2],
    ],
    [[1, 2], [3]],
  ]);
  expect(list.pairs).toHaveLength(1);
  expect(list.points[0]).toMatchObject({ photos: [1, 2], number: 1 });
  expect(list.points[0].at).toEqual([
    [0, 101],
    [0, 2],
  ]);
  expect(list.points[2]).toMatchObject({ number: 3, index: 2 });
});

it("tells two points at the same places apart", () => {
  const list = listOf([
    [[0, 1], [1]],
    [[0, 1], [1]],
  ]);
  expect(new Set(list.points.map((point) => point.key)).size).toBe(2);
});
