import { describe, expect, it } from "vite-plus/test";
import { borderPath, NO_LABEL } from "./seamLines";

function map(width: number, height: number, label: (x: number, y: number) => number) {
  const labels: number[] = [];
  for (let y = 0; y < height; y += 1) for (let x = 0; x < width; x += 1) labels.push(label(x, y));
  return { width, height, labels };
}
const lines = (path: string) => path.split("M").slice(1);

describe("borderPath", () => {
  it("draws one line from edge to edge between two photos", () => {
    const [line, ...rest] = lines(borderPath(map(40, 20, (x) => (x < 10 ? 1 : 2))));
    expect(rest).toEqual([]);
    expect(line.startsWith("250.00 0.00")).toBe(true);
    expect(line.endsWith("250.00 1000.00")).toBe(true);
  });

  it("lets lines meet where three photos meet", () => {
    const found = lines(borderPath(map(40, 40, (x, y) => (y < 20 ? 1 : x < 20 ? 2 : 3))));
    expect(found).toHaveLength(3);
    for (const line of found) expect(line).toContain("500.00 500.00");
  });

  it("closes the line around a place inside another photo and drops specks", () => {
    const inside = (size: number) =>
      borderPath(
        map(40, 40, (x, y) => (x >= 10 && x < 10 + size && y >= 10 && y < 10 + size ? 2 : 1)),
      );
    expect(lines(inside(12))).toHaveLength(1);
    expect(inside(12).endsWith("Z")).toBe(true);
    expect(inside(2)).toBe("");
  });

  it("ignores the border to places without a photo, unless asked for", () => {
    const hole = map(40, 40, (x) => (x < 20 ? 1 : NO_LABEL));
    expect(borderPath(hole)).toBe("");
    expect(borderPath(hole, true)).not.toBe("");
  });
});
