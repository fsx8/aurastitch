import { describe, expect, it } from "vite-plus/test";
import { crowded } from "./crowding";

describe("crowded", () => {
  it("keeps marks that have room", () => {
    expect(
      crowded(
        [
          [0, 0],
          [26, 0],
          [0, 26],
        ],
        26,
      ),
    ).toEqual([false, false, false]);
  });

  it("drops the less important of two that lie on each other", () => {
    expect(
      crowded(
        [
          [50, 50],
          [60, 50],
          // Near the dropped one only.
          [78, 50],
        ],
        26,
      ),
    ).toEqual([false, true, false]);
  });
});
