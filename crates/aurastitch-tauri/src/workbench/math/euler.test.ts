import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vite-plus/test";
import {
  rotationMatrixFromYawPitchRollDeg,
  yawPitchRollDegFromRotationMatrix,
  type RotationMatrix3,
} from "./euler";

/**
 * Parity with the Rust implementation: the fixture is emitted by
 * `cargo run -p aurastitch-core --example euler_fixture` and committed next
 * to this test. Angles use Rust's shortest round-trip f64 formatting, so the
 * tolerances only cover decomposition/recomposition arithmetic.
 */
type FixtureCase = {
  yaw: number;
  pitch: number;
  roll: number;
  matrix: number[];
  decomposed: number[];
  recomposable: boolean;
};

type Fixture = {
  convention: string;
  gimbal_handling: string;
  cases: FixtureCase[];
};

const fixture = JSON.parse(
  fs.readFileSync(path.join(__dirname, "euler-fixture.json"), "utf8"),
) as Fixture;

function asMatrix(rows: number[]): RotationMatrix3 {
  return [
    [rows[0], rows[1], rows[2]],
    [rows[3], rows[4], rows[5]],
    [rows[6], rows[7], rows[8]],
  ];
}

function matrixMaxDiff(a: RotationMatrix3, b: RotationMatrix3): number {
  let max = 0;
  for (let r = 0; r < 3; r++) {
    for (let c = 0; c < 3; c++) {
      max = Math.max(max, Math.abs(a[r][c] - b[r][c]));
    }
  }
  return max;
}

describe("euler TS mirror vs Rust fixture", () => {
  it("fixture covers gimbal-adjacent cases", () => {
    expect(fixture.cases.length).toBeGreaterThanOrEqual(10);
    expect(fixture.cases.some((c) => Math.abs(Math.abs(c.pitch) - 90) < 1e-6)).toBe(true);
  });

  for (const [index, testCase] of fixture.cases.entries()) {
    it(`case ${index}: (${testCase.yaw}, ${testCase.pitch}, ${testCase.roll}) matches Rust`, () => {
      const composed = rotationMatrixFromYawPitchRollDeg(
        testCase.yaw,
        testCase.pitch,
        testCase.roll,
      );
      expect(matrixMaxDiff(composed, asMatrix(testCase.matrix))).toBeLessThanOrEqual(1e-12);

      const [y2, p2, r2] = yawPitchRollDegFromRotationMatrix(asMatrix(testCase.matrix));
      const recomposed = rotationMatrixFromYawPitchRollDeg(y2, p2, r2);
      expect(matrixMaxDiff(recomposed, asMatrix(testCase.matrix))).toBeLessThanOrEqual(1e-9);

      // Away from gimbal lock the decomposition is unique and must equal the
      // Rust decomposition; at gimbal lock only recomposability is promised.
      const gimbal = Math.abs(Math.abs(testCase.pitch) - 90) < 1e-6;
      if (!gimbal) {
        expect(Math.abs(y2 - testCase.decomposed[0])).toBeLessThanOrEqual(1e-6);
        expect(Math.abs(p2 - testCase.decomposed[1])).toBeLessThanOrEqual(1e-6);
        expect(Math.abs(r2 - testCase.decomposed[2])).toBeLessThanOrEqual(1e-6);
      }
    });
  }

  it("decomposes a sample pose at full precision", () => {
    const m = rotationMatrixFromYawPitchRollDeg(-44.7375, 1.4, -1.5);
    const [yaw, pitch, roll] = yawPitchRollDegFromRotationMatrix(m);
    expect(yaw).toBeCloseTo(-44.7375, 9);
    expect(pitch).toBeCloseTo(1.4, 9);
    expect(roll).toBeCloseTo(-1.5, 9);
  });
});
