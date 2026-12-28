/**
 * Multi-row shooting-plan math. Pure computation, no IPC —
 * closed-form values pinned by vitest.
 *
 * n shots at overlap fraction o advance hfov×(1−o) per step; covering C
 * degrees needs n = ceil(1 + (C − fov) / (fov×(1−o))) shots per axis.
 */

export type ShootingPlanInput = {
  /** Horizontal field of view of one shot, degrees. */
  hfovDeg: number;
  /** Vertical field of view of one shot, degrees. */
  vfovDeg: number;
  /** Target horizontal coverage, degrees. */
  coverageHDeg: number;
  /** Target vertical coverage, degrees. */
  coverageVDeg: number;
  /** Desired overlap between neighbors, percent (0-90). */
  overlapPct: number;
  /** Offset odd rows by half a yaw step (staggered capture). */
  stagger: boolean;
};

export type ShootingPlanRow = {
  /** Row pitch in degrees (0 = horizon). */
  pitchDeg: number;
  /** Shots in this row. */
  columns: number;
  /** Yaw of the first shot, degrees. */
  yawStartDeg: number;
  /** Yaw advance per shot, degrees. */
  yawStepDeg: number;
};

export type ShootingPlan = {
  rows: ShootingPlanRow[];
  shotCount: number;
  yawStepDeg: number;
  pitchStepDeg: number;
};

function shotsForStep(coverageDeg: number, fovDeg: number, overlapFraction: number): number {
  const step = fovDeg * (1 - overlapFraction);
  if (coverageDeg <= fovDeg) return 1;
  if (step <= 1e-6) return 1;
  return Math.ceil(1 + (coverageDeg - fovDeg) / step);
}

export function planMultiRowCapture(input: ShootingPlanInput): ShootingPlan {
  const o = Math.min(0.9, Math.max(0, input.overlapPct / 100));
  const yawStepDeg = input.hfovDeg * (1 - o);
  const pitchStepDeg = input.vfovDeg * (1 - o);
  const columns = shotsForStep(input.coverageHDeg, input.hfovDeg, o);
  const rowCount = shotsForStep(input.coverageVDeg, input.vfovDeg, o);

  const yawStartDeg = -((columns - 1) * yawStepDeg) / 2;
  const pitchStartDeg = -((rowCount - 1) * pitchStepDeg) / 2;

  const rows: ShootingPlanRow[] = [];
  for (let r = 0; r < rowCount; r++) {
    const staggerOffset = input.stagger && r % 2 === 1 ? yawStepDeg / 2 : 0;
    rows.push({
      pitchDeg: pitchStartDeg + r * pitchStepDeg,
      columns,
      yawStartDeg: yawStartDeg + staggerOffset,
      yawStepDeg,
    });
  }
  return {
    rows,
    shotCount: rows.reduce((sum, row) => sum + row.columns, 0),
    yawStepDeg,
    pitchStepDeg,
  };
}
