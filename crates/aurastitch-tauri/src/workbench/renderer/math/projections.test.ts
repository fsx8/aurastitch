/**
 * Golden parity tests for the renderer math port.
 *
 * The fixture (`golden/pe-math-fixtures.json`) is generated from the engine's
 * own Rust functions by `crates/aurastitch-tests/src/bin/pe_math_fixtures.rs`
 * (freshness-gated in Rust, so the file cannot drift from the engine). These
 * tests pin the TS port to it at f64 tolerance. Never waive a fixture.
 */

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vite-plus/test";
import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import type { LensParams } from "./lens";
import { bearingFromPixel, distortRadtan, projectWorldDirToPixel, undistortRadtan } from "./lens";
import {
  bearingFromPixelForProjection,
  normalize3,
  worldDirForBaseOutput,
  yawPitchDegForWorldDir,
  type ProjectionId,
  type ProjectionSettings,
} from "./projections";

type Vec3 = [number, number, number];

type WorldDirEntry = {
  case: string;
  projection: ProjectionId;
  x: number;
  y: number;
  dir: Vec3;
};
type PickEntry = {
  case: string;
  projection: ProjectionId;
  x: number;
  y: number;
  uv: [number, number] | null;
};
type LensEntry =
  | { lens: string; kind: "pixel_to_bearing"; x: number; y: number; bearing: Vec3 | null }
  | {
      lens: string;
      kind: "bearing_to_pixel" | "viewpoint_bearing_to_pixel";
      bearing: Vec3;
      px: [number, number] | null;
    };
type YawPitchEntry = { dir: Vec3; yaw: number; pitch: number };
type RotationEntry = { yaw: number; pitch: number; roll: number; matrix: number[][] };

type Fixture = {
  version: number;
  world_dir: WorldDirEntry[];
  pick: PickEntry[];
  lens: LensEntry[];
  yaw_pitch: YawPitchEntry[];
  rotation: RotationEntry[];
};

const fixture: Fixture = JSON.parse(
  readFileSync(join(__dirname, "golden", "pe-math-fixtures.json"), "utf8"),
);

/** f64 tolerance: relative 1e-9 with an absolute floor near zero. */
function expectClose(actual: number, expected: number, rel = 1e-9, abs = 1e-9): void {
  const tol = Math.max(abs, rel * Math.abs(expected));
  expect(Math.abs(actual - expected)).toBeLessThanOrEqual(tol);
}

function expectVecClose(actual: Vec3 | number[] | null, expected: Vec3 | null): void {
  if (expected === null) {
    expect(actual).toBeNull();
    return;
  }
  expect(actual).not.toBeNull();
  const a = actual as number[];
  for (let i = 0; i < 3; i++) expectClose(a[i], expected[i]);
}

// Case → (settings, base size, offsets, rect hfov, crop) mirroring the
// generator's `editor_cases` (kept in sync; the grid itself comes from Rust).
const CASES: Record<
  string,
  {
    settings: ProjectionSettings;
    baseW: number;
    baseH: number;
    offU: number;
    offV: number;
    rectHfov: number;
    crop?: { x: number; y: number; width: number; height: number };
  }
> = {
  default: {
    settings: {
      equirectangular_compression: 0,
      cylindrical_compression: 0,
      mercator_compression: 0,
      vedutismo_compression: 0,
    },
    baseW: 512,
    baseH: 256,
    offU: 0,
    offV: 0,
    rectHfov: 90,
  },
  compressed: {
    settings: {
      equirectangular_compression: 0.5,
      cylindrical_compression: 0.25,
      mercator_compression: 0.75,
      vedutismo_compression: 0.3,
    },
    baseW: 512,
    baseH: 256,
    offU: 0,
    offV: 0,
    rectHfov: 90,
  },
  "max-compression": {
    settings: {
      equirectangular_compression: 1,
      cylindrical_compression: 1,
      mercator_compression: 1,
      vedutismo_compression: 1,
    },
    baseW: 512,
    baseH: 256,
    offU: 0,
    offV: 0,
    rectHfov: 90,
  },
  offsets: {
    settings: {
      equirectangular_compression: 0,
      cylindrical_compression: 0,
      mercator_compression: 0,
      vedutismo_compression: 0,
    },
    baseW: 512,
    baseH: 256,
    offU: 0.125,
    offV: -0.0625,
    rectHfov: 90,
  },
  "wide-rect": {
    settings: {
      equirectangular_compression: 0,
      cylindrical_compression: 0,
      mercator_compression: 0,
      vedutismo_compression: 0,
    },
    baseW: 640,
    baseH: 384,
    offU: 0,
    offV: 0,
    rectHfov: 120,
  },
  cropped: {
    settings: {
      equirectangular_compression: 0.4,
      cylindrical_compression: 0,
      mercator_compression: 0,
      vedutismo_compression: 0,
    },
    baseW: 512,
    baseH: 256,
    offU: 0,
    offV: 0,
    rectHfov: 100,
    crop: { x: 48, y: 32, width: 320, height: 192 },
  },
};

const LENS_SETS: Record<string, LensParams | null> = {
  pinhole: null,
  mild: { fx: 800, fy: 801, cx: 320, cy: 240, k1: -0.12, k2: 0.03, k3: 0, p1: 0.001, p2: -0.002 },
  "strong-k1": {
    fx: 420,
    fy: 418.5,
    cx: 399.5,
    cy: 299.5,
    k1: -0.45,
    k2: 0.21,
    k3: -0.05,
    p1: 0.004,
    p2: -0.006,
  },
  // ADR-0022 fisheye sets — MUST mirror the generator's `lens_sets`
  // (pe_math_fixtures.rs), same names, same derivation. The equidistant
  // focal is f_eq = r_circle / θ_max (circular = min(w,h)/2, fullframe =
  // diagonal); fov/2 via the Rust to_radians association.
  "fisheye-c180": {
    fx: 240 / (180 * 0.5 * (Math.PI / 180)),
    fy: 240 / (180 * 0.5 * (Math.PI / 180)),
    cx: 319.5,
    cy: 239.5,
    k1: 0,
    k2: 0,
    k3: 0,
    p1: 0,
    p2: 0,
    kind: "FisheyeEquidistant",
    fisheye: { format: "Circular", fov_deg: 180 },
  },
  "fisheye-c180-kp": {
    fx: 240 / (180 * 0.5 * (Math.PI / 180)),
    fy: 240 / (180 * 0.5 * (Math.PI / 180)),
    cx: 319.5,
    cy: 239.5,
    k1: -0.12,
    k2: 0.03,
    k3: 0,
    p1: 0.001,
    p2: -0.002,
    kind: "FisheyeEquidistant",
    fisheye: { format: "Circular", fov_deg: 180 },
  },
  "fisheye-ff210": {
    fx: 400 / (210 * 0.5 * (Math.PI / 180)),
    fy: 400 / (210 * 0.5 * (Math.PI / 180)),
    cx: 319.5,
    cy: 239.5,
    k1: 0,
    k2: 0,
    k3: 0,
    p1: 0,
    p2: 0,
    kind: "FisheyeEquidistant",
    fisheye: { format: "Fullframe", fov_deg: 210 },
  },
};

describe("PE math golden fixtures (engine parity)", () => {
  it("covers all 13 projections across every case", () => {
    const projections = new Set(fixture.world_dir.map((e) => e.projection));
    expect(projections.size).toBe(13);
    const cases = new Set(fixture.world_dir.map((e) => e.case));
    expect(cases.size).toBe(Object.keys(CASES).length);
  });

  it(`world_dir grid matches the engine (${fixture.world_dir.length} samples)`, () => {
    for (const entry of fixture.world_dir) {
      const c = CASES[entry.case];
      // The engine wrapper adds the crop offset; the TS core takes base coords.
      const x = entry.x + (c.crop?.x ?? 0);
      const y = entry.y + (c.crop?.y ?? 0);
      const dir = worldDirForBaseOutput(
        entry.projection,
        c.settings,
        c.baseW,
        c.baseH,
        x,
        y,
        c.rectHfov,
        c.offU,
        c.offV,
      );
      expectVecClose(normalize3(dir), entry.dir);
    }
  });

  it(`pick inverse grid matches the engine (${fixture.pick.length} samples)`, () => {
    for (const entry of fixture.pick) {
      const c = CASES[entry.case];
      const dir = worldDirForBaseOutput(
        entry.projection,
        c.settings,
        c.baseW,
        c.baseH,
        entry.x + (c.crop?.x ?? 0),
        entry.y + (c.crop?.y ?? 0),
        c.rectHfov,
        c.offU,
        c.offV,
      );
      // The engine picking inverse takes the *view-space* direction. The
      // generator uses an identity global rotation, so world == view.
      const uv = bearingFromPixelForProjection(
        entry.projection,
        c.settings,
        c.baseW,
        c.baseH,
        normalize3(dir),
        c.rectHfov,
        c.offU,
        c.offV,
      );
      if (entry.uv === null) {
        expect(uv).toBeNull();
      } else {
        expect(uv).not.toBeNull();
        expectClose(uv![0], entry.uv[0]);
        expectClose(uv![1], entry.uv[1]);
      }
    }
  });

  it(`lens grid matches the engine (${fixture.lens.length} samples)`, () => {
    const rot = [
      [1, 0, 0],
      [0, 1, 0],
      [0, 0, 1],
    ];
    for (const entry of fixture.lens) {
      const params = LENS_SETS[entry.lens];
      const intrinsics =
        params === null
          ? { kind: "pinhole" as const, focalLengthPx: 800 }
          : { kind: "lens" as const, lens: params };
      if (entry.kind === "pixel_to_bearing") {
        const bearing = bearingFromPixel({
          intrinsics,
          imgW: 640,
          imgH: 480,
          xPx: entry.x,
          yPx: entry.y,
        });
        expectVecClose(bearing, entry.bearing);
      } else {
        const px = projectWorldDirToPixel({
          rotWorldFromCam: rot,
          intrinsics,
          imgW: 640,
          imgH: 480,
          wdir: entry.bearing,
          translation: entry.kind === "viewpoint_bearing_to_pixel" ? [0.02, -0.01, 0.015] : null,
          planeAxis: "z",
        });
        if (entry.px === null) {
          expect(px).toBeNull();
        } else {
          expect(px).not.toBeNull();
          expectClose(px![0], entry.px[0]);
          expectClose(px![1], entry.px[1]);
        }
      }
    }
  });

  it("yaw/pitch decomposition matches the engine", () => {
    for (const entry of fixture.yaw_pitch) {
      const [yaw, pitch] = yawPitchDegForWorldDir(entry.dir);
      expectClose(yaw, entry.yaw);
      expectClose(pitch, entry.pitch);
    }
  });

  it("rotation composition matches the engine", () => {
    for (const entry of fixture.rotation) {
      const m = rotationMatrixFromYawPitchRollDeg(entry.yaw, entry.pitch, entry.roll);
      for (let r = 0; r < 3; r++) {
        for (let c = 0; c < 3; c++) {
          expectClose(m[r][c], entry.matrix[r][c]);
        }
      }
    }
  });
});

describe("radtan internal consistency (mirrors model.rs unit tests)", () => {
  const p = LENS_SETS.mild!;

  it("distort/undistort roundtrip", () => {
    for (const [x, y] of [
      [0, 0],
      [0.05, -0.02],
      [0.1, 0.08],
      [-0.15, 0.12],
    ]) {
      const [xd, yd] = distortRadtan(p, x, y);
      // Residual-checked Newton: these mild in-domain points converge;
      // null only happens past the valid domain (asserted in lens.test.ts).
      const undistorted = undistortRadtan(p, xd, yd);
      expect(undistorted).not.toBeNull();
      const [xu, yu] = undistorted as [number, number];
      expect(Math.abs(xu - x)).toBeLessThan(1e-8);
      expect(Math.abs(yu - y)).toBeLessThan(1e-8);
    }
  });

  it("rectilinear pan is a re-projection, not a translation (R-3 regression)", () => {
    // Under a 90° rectilinear view the world-bearing delta of a fixed 10px
    // pointer pan depends on WHERE the pan happens (the tan nonlinearity):
    // ~2.24° at the canvas center vs ~1.19° near the edge. A translation
    // hypothesis (panU interpreted as a constant world-angle-per-pixel)
    // predicts the SAME delta at both positions (ratio 1.0) — the re-projected
    // pan discriminates against it with a ~1.9x ratio.
    const settings = CASES.default.settings;
    const angleBetween = (a: Vec3, b: Vec3): number => {
      const na = normalize3(a);
      const nb = normalize3(b);
      return Math.acos(Math.max(-1, Math.min(1, na[0] * nb[0] + na[1] * nb[1] + na[2] * nb[2])));
    };
    const panDelta = (x: number): number =>
      (180 / Math.PI) *
      angleBetween(
        worldDirForBaseOutput("rectilinear", settings, 512, 256, x, 128, 90, 0, 0),
        worldDirForBaseOutput("rectilinear", settings, 512, 256, x + 10, 128, 90, 0, 0),
      );
    const center = panDelta(246);
    const edge = panDelta(490);
    expect(center).toBeGreaterThan(0);
    expect(edge).toBeGreaterThan(0);
    // Tan nonlinearity: the center pan rotates the view materially more than
    // the same screen-space pan at the edge (translation would give ~1.0x).
    expect(center / edge).toBeGreaterThan(1.6);
    // The engine's closed-form map pins the expected magnitudes (guard
    // against a global scale drift hiding inside the ratio).
    expect(center).toBeGreaterThan(2);
    expect(center).toBeLessThan(3);
  });
});
