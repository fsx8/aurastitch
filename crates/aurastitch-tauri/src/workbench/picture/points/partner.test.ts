import { describe, expect, it } from "vite-plus/test";
import { findPartner, type GreyPart } from "./partner";

type Place = [number, number];
/** Smooth spots of random brightness, which never repeat. */
function texture(x: number, y: number): number {
  const at = (i: number, j: number) => {
    const wave = Math.sin(i * 127.1 + j * 311.7) * 43758.5453;
    return 40 + 160 * (wave - Math.floor(wave));
  };
  const [i, j] = [Math.floor(x / 9), Math.floor(y / 9)];
  const [u, v] = [x / 9 - i, y / 9 - j].map((t) => t * t * (3 - 2 * t));
  const upper = at(i, j) * (1 - u) + at(i + 1, j) * u;
  const lower = at(i, j + 1) * (1 - u) + at(i + 1, j + 1) * u;
  return upper * (1 - v) + lower * v;
}

/** 120 x 120 pixels, each two pixels of the photo wide. */
function part(shade: (x: number, y: number) => number): GreyPart {
  const [width, height, scale] = [120, 120, 2];
  const data = new Float32Array(width * height);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) data[y * width + x] = shade(x * scale, y * scale);
  }
  return { width, height, scale, x: 0, y: 0, data };
}
const turned =
  (angle: number, middle: Place) =>
  (at: Place): Place => {
    const [x, y] = [at[0] - middle[0], at[1] - middle[1]];
    const [c, s] = [Math.cos(angle), Math.sin(angle)];
    return [middle[0] + c * x - s * y, middle[1] + s * x + c * y];
  };

describe("the partner of a point", () => {
  it("is found beside the place where the positions put it", () => {
    const from = part((x, y) => texture(x, y));
    const to = part((x, y) => texture(x - 11, y + 7));
    const found = findPartner(from, to, [120, 120], (at) => at);
    expect(found?.sure).toBe(true);
    expect(found?.at[0]).toBeCloseTo(131, 0);
    expect(found?.at[1]).toBeCloseTo(113, 0);
  });

  it("is found in a photo that was held at an angle and is brighter", () => {
    const there = turned(0.35, [120, 120]);
    const back = turned(-0.35, [120, 120]);
    const from = part(texture);
    const to = part((x, y) => 30 + 0.8 * texture(...back([x - 6, y - 4])));
    const found = findPartner(from, to, [120, 120], there);
    expect(found?.sure).toBe(true);
    expect(Math.hypot(found!.at[0] - 126, found!.at[1] - 124)).toBeLessThan(0.7);
  });

  it("is only a guess in clear sky, in a repeating pattern and in another scene", () => {
    const plain = part((_, y) => 180 + y * 0.01);
    expect(findPartner(plain, plain, [120, 120], (at) => at)).toEqual({
      at: [120, 120],
      sure: false,
    });
    const fence = part((x) => (Math.floor(x / 10) % 2 ? 200 : 60));
    expect(findPartner(fence, fence, [120, 120], (at) => at)?.sure).toBe(false);
    const other = part((x, y) => 120 + 50 * Math.sin(x * y * 0.013));
    expect(findPartner(part(texture), other, [120, 120], (at) => at)?.sure).toBe(false);
  });

  it("is missing where the other photo does not reach", () => {
    expect(findPartner(part(texture), part(texture), [120, 120], () => null)).toBeNull();
  });
});
