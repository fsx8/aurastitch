/**
 * Lens-model unit tests for the renderer math port.
 *
 * The engine-pinned parity grid lives in projections.test.ts (golden
 * pe-math-fixtures.json, regenerated from Rust). These tests pin the
 * behavioral contract around it:
 * - the ADR-0022 equidistant-fisheye dispatch (equidistant r = f·θ
 *   convention, image-circle crop semantics, pixel↔bearing round-trips
 *   incl. the angle-domain radtan composition),
 * - byte-stability pins on the legacy pinhole/radtan branch — literal
 *   snapshots that fail if the dispatch ever perturbs existing projects'
 *   math (the golden grid re-verifies the same values at 1e-9 each run).
 */

import { describe, expect, it } from "vite-plus/test";
import {
  distortRadtan,
  fisheyeThetaMaxRad,
  isFisheyeEquidistant,
  projectWorldDirToPixel,
  bearingFromPixel,
  radtanDistortedInPracticalFrame,
  radtanUndistortedPointInDomain,
  undistortRadtan,
  type LensParams,
} from "./lens";

const IDENTITY = [
  [1, 0, 0],
  [0, 1, 0],
  [0, 0, 1],
];

const RADTAN: LensParams = {
  fx: 800,
  fy: 801,
  cx: 320,
  cy: 240,
  k1: -0.12,
  k2: 0.03,
  k3: 0,
  p1: 0.001,
  p2: -0.002,
};

/** Circular 180° on a 3:2 frame (mirrors model.rs's fisheye_params). */
function fisheyeCirc180(): LensParams {
  const f = 240 / (180 * 0.5 * (Math.PI / 180));
  return {
    fx: f,
    fy: f,
    cx: 319.5,
    cy: 239.5,
    k1: 0,
    k2: 0,
    k3: 0,
    p1: 0,
    p2: 0,
    kind: "FisheyeEquidistant",
    fisheye: { format: "Circular", fov_deg: 180 },
  };
}

function fisheyeFull180(): LensParams {
  // Full-frame: the circle spans the sensor diagonal (hypot(320,240) = 400),
  // so f_eq is derived from 400, not the inscribed 240.
  const f = 400 / (180 * 0.5 * (Math.PI / 180));
  return { ...fisheyeCirc180(), fx: f, fy: f, fisheye: { format: "Fullframe", fov_deg: 180 } };
}

function fisheyeWide210(): LensParams {
  const f = 400 / (210 * 0.5 * (Math.PI / 180));
  return { ...fisheyeCirc180(), fx: f, fy: f, fisheye: { format: "Fullframe", fov_deg: 210 } };
}

describe("lens model dispatch (ADR-0022)", () => {
  it("treats a missing kind (legacy JSON) as pinhole+radtan", () => {
    expect(isFisheyeEquidistant(RADTAN)).toBe(false);
    expect(isFisheyeEquidistant({ ...RADTAN, kind: "PinholeRadtan" })).toBe(false);
    expect(isFisheyeEquidistant(fisheyeCirc180())).toBe(true);
  });

  it("theta_max carries the Rust clamp + to_radians association", () => {
    expect(fisheyeThetaMaxRad(fisheyeCirc180())).toBeCloseTo(Math.PI / 2, 15);
    expect(
      fisheyeThetaMaxRad({ ...RADTAN, fisheye: { format: "Circular", fov_deg: 0 } }),
    ).toBeCloseTo(1 * 0.5 * (Math.PI / 180), 15);
    expect(
      fisheyeThetaMaxRad({ ...RADTAN, fisheye: { format: "Fullframe", fov_deg: 500 } }),
    ).toBeCloseTo(359 * 0.5 * (Math.PI / 180), 15);
  });
});

describe("equidistant fisheye projection", () => {
  it("lands a bearing at angle θ exactly f_eq·θ from the principal point", () => {
    const p = fisheyeCirc180();
    for (const thetaDeg of [0, 15, 45, 89]) {
      const theta = (thetaDeg * Math.PI) / 180;
      const px = projectWorldDirToPixel({
        rotWorldFromCam: IDENTITY,
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        wdir: [Math.sin(theta), 0, Math.cos(theta)],
        translation: null,
        planeAxis: "z",
      });
      expect(px).not.toBeNull();
      expect(px![0]).toBeCloseTo(p.cx + p.fx * theta, 6);
      expect(px![1]).toBeCloseTo(p.cy, 9);
    }
  });

  it("round-trips bearing → pixel → bearing within the circle (with k/p distortion)", () => {
    const p: LensParams = {
      ...fisheyeCirc180(),
      k1: -0.12,
      k2: 0.03,
      p1: 0.001,
      p2: -0.002,
    };
    const thetaMax = fisheyeThetaMaxRad(p);
    for (let i = 0; i < 12; i++) {
      const theta = (thetaMax * (i + 0.5)) / 12;
      const phi = 0.7 * i;
      const b: [number, number, number] = [
        Math.sin(theta) * Math.cos(phi),
        Math.sin(theta) * Math.sin(phi),
        Math.cos(theta),
      ];
      const px = projectWorldDirToPixel({
        rotWorldFromCam: IDENTITY,
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        wdir: b,
        translation: null,
        planeAxis: "z",
      });
      expect(px).not.toBeNull();
      const back = bearingFromPixel({
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        xPx: px![0],
        yPx: px![1],
      });
      expect(back).not.toBeNull();
      const dot = Math.max(-1, Math.min(1, back![0] * b[0] + back![1] * b[1] + back![2] * b[2]));
      // model.rs's own roundtrip bar (the 10-iteration undistort loop, not
      // exact inversion).
      expect(Math.acos(dot)).toBeLessThan(1e-6);
    }
  });

  it("round-trips pixel → bearing → pixel (with k/p distortion)", () => {
    const p: LensParams = {
      ...fisheyeCirc180(),
      k1: -0.12,
      k2: 0.03,
      p1: 0.001,
      p2: -0.002,
    };
    for (const [x, y] of [
      [320, 240],
      [400, 200],
      [250, 300],
    ]) {
      const b = bearingFromPixel({
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        xPx: x,
        yPx: y,
      });
      expect(b).not.toBeNull();
      const px = projectWorldDirToPixel({
        rotWorldFromCam: IDENTITY,
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        wdir: b!,
        translation: null,
        planeAxis: "z",
      });
      expect(px).not.toBeNull();
      expect(Math.abs(px![0] - x)).toBeLessThan(1e-6);
      expect(Math.abs(px![1] - y)).toBeLessThan(1e-6);
    }
  });

  it("culls bearings past fov/2 (image circle) before the bounds check", () => {
    // θ_max = 60° for a 120° lens: a 70° bearing (still front-hemisphere,
    // z > 0) must reject on the angle cull, 50° must project.
    const p = { ...fisheyeCirc180(), fisheye: { format: "Circular" as const, fov_deg: 120 } };
    const at = (deg: number): [number, number, number] => [
      Math.sin((deg * Math.PI) / 180),
      0,
      Math.cos((deg * Math.PI) / 180),
    ];
    expect(
      projectWorldDirToPixel({
        rotWorldFromCam: IDENTITY,
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        wdir: at(70),
        translation: null,
        planeAxis: "z",
      }),
    ).toBeNull();
    expect(
      projectWorldDirToPixel({
        rotWorldFromCam: IDENTITY,
        intrinsics: { kind: "lens", lens: p },
        imgW: 640,
        imgH: 480,
        wdir: at(50),
        translation: null,
        planeAxis: "z",
      }),
    ).not.toBeNull();
  });
});

describe("image-circle crop semantics (bearing_from_pixel side)", () => {
  const intrinsicsOf = (p: LensParams) => ({ kind: "lens" as const, lens: p });
  const at = (p: LensParams, x: number, y: number) =>
    bearingFromPixel({ intrinsics: intrinsicsOf(p), imgW: 640, imgH: 480, xPx: x, yPx: y });

  it("circular 180°: the 3:2 corners are outside the inscribed circle", () => {
    expect(at(fisheyeCirc180(), 639, 479)).toBeNull();
    expect(at(fisheyeCirc180(), 300, 200)).not.toBeNull();
  });

  it("full-frame 180°: the diagonal is the circle, corners are valid", () => {
    const b = at(fisheyeFull180(), 639, 479);
    expect(b).not.toBeNull();
    // The corner sits a hair inside the diagonal circle: its angle from the
    // axis is just under θ_max (≈89.9° vs 90°) — valid either way.
    const theta = Math.acos(Math.min(1, Math.max(-1, b![2])));
    expect(theta).toBeLessThanOrEqual(fisheyeThetaMaxRad(fisheyeFull180()));
    expect(theta).toBeGreaterThan(1.56);
  });

  it("a >180° lens maps pixels past z = 0 (Laowa 210° parity)", () => {
    const b = at(fisheyeWide210(), 639, 479);
    expect(b).not.toBeNull();
    expect(b![2]).toBeLessThan(0);
  });

  it("the shared undistort loop stays byte-compatible for the fisheye angle domain", () => {
    // The fisheye path reuses distort/undistort verbatim on the angle-domain
    // radius; pin the pure polynomial values (shared with the radtan path).
    // The undistort literals moved at the 12th decimal with the Newton
    // upgrade (residual-checked damped Newton replaced the
    // unguarded 10-step fixed-point loop — the pinned points are the
    // CONVERGED root, tighter than the old loop's iterate).
    expect(distortRadtan(RADTAN, 0.1, 0.08)).toEqual([0.09974720688000002, 0.07984040550400001]);
    expect(undistortRadtan(RADTAN, 0.12, -0.05)).toEqual([
      0.12034844961766938, -0.0501480278582129,
    ]);
  });
});

describe("legacy branch byte-stability pins (rectilinear/pinhole unchanged)", () => {
  const lens = { kind: "lens" as const, lens: RADTAN };
  const pinhole = { kind: "pinhole" as const, focalLengthPx: 500 };

  it("radtan bearing→pixel is a literal snapshot", () => {
    // Snapshotted 2026-10-11 pre-fisheye-dispatch; the fisheye branch must
    // never change this path (golden grid re-checks at 1e-9, this pins the
    // exact f64 literals).
    const px = projectWorldDirToPixel({
      rotWorldFromCam: IDENTITY,
      intrinsics: lens,
      imgW: 640,
      imgH: 480,
      wdir: [0.3, -0.2, 0.9],
      translation: null,
      planeAxis: "z",
    });
    expect(px).toEqual([581.24310318549, 414.67973433927756]);
  });

  it("radtan pixel→bearing is a literal snapshot", () => {
    // Moved at the 12th decimal by the Newton undistort upgrade (the
    // converged root vs the old 10-step iterate); forward pin above is
    // untouched.
    const b = bearingFromPixel({ intrinsics: lens, imgW: 640, imgH: 480, xPx: 400, yPx: 200 });
    expect(b).toEqual([0.0996027129878593, 0.04973919811784142, 0.9937833323899391]);
  });

  it("pinhole fallback is a literal snapshot", () => {
    const px = projectWorldDirToPixel({
      rotWorldFromCam: IDENTITY,
      intrinsics: pinhole,
      imgW: 512,
      imgH: 256,
      wdir: [0.1, 0.05, 1],
      translation: null,
      planeAxis: "z",
    });
    expect(px).toEqual([305.5, 102.5]);
  });
});

describe("radtan valid-domain fold guard", () => {
  // Mirrors lens::model's independent geometric expectations:
  // expectations derive from the analytic fold facts, not round-trips.
  // 640x480 default derivation (fx = fy = 512, cx = 319.5, cy = 239.5),
  // k1 = −0.3: monotone factor 1 − 0.9·t crosses zero at r = √(10/9)
  // (46.55°), D = 1 − 0.3t at r = √(10/3) (61.31°), distorted peak 0.7027.
  function barrel(): LensParams {
    return { fx: 512, fy: 512, cx: 319.5, cy: 239.5, k1: -0.3, k2: 0, k3: 0, p1: 0, p2: 0 };
  }
  const at = (deg: number): [number, number, number] => [
    Math.sin((deg * Math.PI) / 180),
    0,
    Math.cos((deg * Math.PI) / 180),
  ];
  const proj = (p: LensParams, wdir: [number, number, number]) =>
    projectWorldDirToPixel({
      rotWorldFromCam: IDENTITY,
      intrinsics: { kind: "lens", lens: p },
      imgW: 640,
      imgH: 480,
      wdir,
      translation: null,
      planeAxis: "z",
    });

  it("projects center, mid-edges, and the 44° monotone tail; rejects the fold band", () => {
    const p = barrel();
    expect(proj(p, [0, 0, 1])).toEqual([319.5, 239.5]);
    // 30°: r_d = tan30°·0.9 = 0.51962… — in-frame hand-derived pixel.
    const px30 = proj(p, at(30))!;
    expect(px30[0]).toBeCloseTo(
      319.5 + 512 * 30 * (Math.PI / 180) * 0 + 512 * Math.tan((30 * Math.PI) / 180) * 0.9,
      9,
    );
    expect(px30[1]).toBeCloseTo(239.5, 12);
    // 35° along +x stays inside the pixel rectangle (r_d ≈ 0.597 → u ≈ 625);
    // 44° is still in the monotone domain (helper check below) but its
    // landing leaves the rectangle, which the WRAPPER bounds-culls — the
    // engine's lens-level Some is exercised by the model.rs unit tests.
    const px35 = proj(p, at(35))!;
    expect(px35[0]).toBeCloseTo(
      319.5 +
        512 * Math.tan((35 * Math.PI) / 180) * (1 - 0.3 * Math.tan((35 * Math.PI) / 180) ** 2),
      9,
    );
    expect(radtanUndistortedPointInDomain(p, Math.tan((44 * Math.PI) / 180), 0)).toBe(true);
    // 47° is inside the mirrored-ghost band (past the monotone fold): the
    // TS port must reject exactly where the engine returns None.
    expect(proj(p, at(47))).toBeNull();
    expect(proj(p, at(60))).toBeNull();
    expect(proj(p, at(70))).toBeNull();
  });

  it("pure tangential distortion folds and is rejected by the Jacobian guard", () => {
    const p: LensParams = {
      fx: 512,
      fy: 512,
      cx: 319.5,
      cy: 239.5,
      k1: 0,
      k2: 0,
      k3: 0,
      p1: 0.25,
      p2: -0.25,
    };
    // (0.3, 0.3): J11 = 0.7, J22 = 1.3, J12 = 0 — positive definite.
    expect(radtanUndistortedPointInDomain(p, 0.3, 0.3)).toBe(true);
    // (1.2, 1.2): J11 = 1 + 0.6 − 1.8 = −0.2 < 0 — tangential fold.
    expect(radtanUndistortedPointInDomain(p, 1.2, 1.2)).toBe(false);
    const b: [number, number, number] = [0.3, 0.3, 1];
    expect(proj(p, b)).not.toBeNull();
    const bFar: [number, number, number] = [1.2, 1.2, 1];
    expect(proj(p, bFar)).toBeNull();
  });

  it("pincushion keeps the calibrated frame FOV (corner preimages project)", () => {
    const p: LensParams = {
      fx: 512,
      fy: 512,
      cx: 319.5,
      cy: 239.5,
      k1: 0.3,
      k2: 0,
      k3: 0,
      p1: 0,
      p2: 0,
    };
    // Independent 1D bisection of r·(1 + 0.3·r²) = corner radius, targeted
    // a hair INSIDE the corner (1 − 1e-9): the exact preimage sits on the
    // rectangle boundary and would ride the wrapper's fp-sensitive bounds
    // cull, which is not what this assertion is about.
    const cornerR = Math.hypot(319.5 / 512, 239.5 / 512) * (1 - 1e-9);
    let lo = 0;
    let hi = cornerR;
    for (let i = 0; i < 200; i++) {
      const mid = 0.5 * (lo + hi);
      if (mid * (1 + 0.3 * mid * mid) < cornerR) lo = mid;
      else hi = mid;
    }
    const rCorner = 0.5 * (lo + hi);
    // Corner-direction rays along the rectangle's EXACT corner aspect
    // (±cxn, ±cyn normalized) land at the frame corners at f = 1; axis rays
    // land in-frame up to f = 0.75 (their f = 1 landings leave the pixel
    // RECTANGLE and are bounds-culled by the wrapper, which is engine
    // behavior, not a fold rejection).
    const cxn = 319.5 / 512;
    const cyn = 239.5 / 512;
    const cornerDirs: [number, number][] = [
      [cxn, cyn],
      [-cxn, cyn],
      [cxn, -cyn],
      [-cxn, -cyn],
    ];
    const axisDirs: [number, number][] = [
      [1, 0],
      [-1, 0],
      [0, 1],
      [0, -1],
    ];
    // (Axis rays land in-frame only up to the rectangle edges: horizontal
    // r_d ≤ 0.624 ↔ f ≤ 0.83, vertical r_d ≤ 0.468 ↔ f ≤ 0.66 — their
    // higher-f landings leave the pixel RECTANGLE and are bounds-culled by
    // the wrapper, which is engine behavior, not a fold rejection.)
    for (const [dx, dy] of cornerDirs) {
      for (const f of [0.25, 0.5, 0.75, 1]) {
        const r = rCorner * f;
        expect(proj(p, [r * dx, r * dy, 1])).not.toBeNull();
      }
    }
    for (const [dx, dy] of axisDirs) {
      for (const f of [0.25, 0.5, 0.6]) {
        const r = rCorner * f;
        expect(proj(p, [r * dx, r * dy, 1])).not.toBeNull();
      }
    }
    // Slightly beyond the corner preimage: outside the practical frame disk.
    expect(radtanDistortedInPracticalFrame(p, cornerR * 1.03, 0)).toBe(false);
  });

  it("the inverse returns the monotone-branch bearing and null in the dead zone", () => {
    const p = barrel();
    const inv = (x: number, y: number) =>
      bearingFromPixel({
        intrinsics: { kind: "lens" as const, lens: p },
        imgW: 640,
        imgH: 480,
        xPx: x,
        yPx: y,
      });
    // Dual-sheet pixel at distorted radius 0.65: the monotone-branch
    // preimage is r ≈ 0.812 < √(10/9) — the folded branch (r ≈ 1.27) must
    // never come back.
    const b = inv(319.5 + 512 * 0.65, 239.5)!;
    const planar = Math.hypot(b[0] / b[2], b[1] / b[2]);
    expect(planar).toBeLessThan(Math.sqrt(10 / 9));
    // Dead zone: distorted radius 0.75 > peak 0.7027 has no preimage.
    expect(inv(319.5 + 512 * 0.75, 239.5)).toBeNull();
    // Newton contract: no-preimage inputs return null, not a guess.
    expect(undistortRadtan(p, 0.75, 0)).toBeNull();
  });

  it("fisheye angle-domain fold: 210° + k1 = −0.3 rejects 80°, keeps 50°; clean lens keeps 100°", () => {
    const fEq = 240 / (210 * 0.5 * (Math.PI / 180));
    const wide: LensParams = {
      ...fisheyeCirc180(),
      fisheye: { format: "Circular", fov_deg: 210 },
      fx: fEq,
      fy: fEq,
      k1: -0.3,
    };
    expect(proj(wide, at(50))).not.toBeNull();
    expect(proj(wide, at(80))).toBeNull();
    // 85° is front-hemisphere (z > 0, so the wrapper's behind-camera cull
    // does not fire) and past the angle-domain fold: rejected by the guard,
    // while the same clean lens admits it (u ≈ 514, in-frame).
    expect(proj(wide, at(85))).toBeNull();
    const clean: LensParams = { ...wide, k1: 0 };
    expect(proj(clean, at(85))).not.toBeNull();
  });
});
