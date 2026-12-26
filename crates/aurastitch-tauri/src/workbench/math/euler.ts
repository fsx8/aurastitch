/**
 * TS mirror of the Rust Euler ↔ rotation-matrix utilities.
 *
 * Framework-free by design (E4's PE renderer imports this module) and
 * behaviorally pinned to the Rust implementation:
 * `crates/aurastitch-core/src/euler.rs`, convention reference
 * `rotation_matrix_from_yaw_pitch_roll_deg` in
 * `crates/aurastitch-core/src/panorama.rs`:
 *
 * - degrees, right-handed world (+Z forward, +X right, +Y up)
 * - intrinsic yaw (Y axis) → pitch (X axis) → roll (Z axis):
 *   `R = R_yaw * R_pitch * R_roll`
 * - at gimbal lock (|cos(pitch)| < 1e-8) decomposition pins roll = 0; the
 *   recomposition still reproduces the input matrix exactly.
 *
 * Regenerate the parity fixture with
 * `cargo run -p aurastitch-core --example euler_fixture` (output committed as
 * `euler-fixture.json` next to this file; see euler.test.ts).
 */

/** Row-major 3x3 rotation matrix (`m[row][col]`), matching `CameraPose.rotation`. */
export type RotationMatrix3 = [
  [number, number, number],
  [number, number, number],
  [number, number, number],
];

/** Tolerance under which a rotation is treated as gimbal-locked. */
const GIMBAL_EPS = 1e-8;

const DEG = 180 / Math.PI;
const RAD = Math.PI / 180;

/** Compose the rotation matrix for Euler angles in degrees. */
export function rotationMatrixFromYawPitchRollDeg(
  yawDeg: number,
  pitchDeg: number,
  rollDeg: number,
): RotationMatrix3 {
  const yaw = yawDeg * RAD;
  const pitch = pitchDeg * RAD;
  const roll = rollDeg * RAD;
  const sy = Math.sin(yaw);
  const cy = Math.cos(yaw);
  const sp = Math.sin(pitch);
  const cp = Math.cos(pitch);
  const sr = Math.sin(roll);
  const cr = Math.cos(roll);

  return [
    [cy * cr + sy * sp * sr, -cy * sr + sy * sp * cr, sy * cp],
    [cp * sr, cp * cr, -sp],
    [-sy * cr + cy * sp * sr, sy * sr + cy * sp * cr, cy * cp],
  ];
}

/**
 * Decompose a rotation matrix into `(yawDeg, pitchDeg, rollDeg)` degrees.
 *
 * Unique away from gimbal lock (yaw/roll in `(-180, 180]`, pitch in
 * `[-90, 90]`); at gimbal lock roll is pinned to 0 and yaw carries the
 * observable combination.
 */
export function yawPitchRollDegFromRotationMatrix(m: RotationMatrix3): [number, number, number] {
  const syCp = m[0][2];
  const cyCp = m[2][2];
  const negSp = m[1][2];
  const sp = -negSp;
  const cp = Math.hypot(syCp, cyCp);

  if (cp < GIMBAL_EPS) {
    const pitchDeg = Math.atan2(sp, 0.0) * DEG;
    const yawRad = sp > 0 ? Math.atan2(m[0][1], m[0][0]) : Math.atan2(-m[0][1], m[0][0]);
    return [yawRad * DEG, pitchDeg, 0];
  }
  const yawDeg = Math.atan2(syCp, cyCp) * DEG;
  const pitchDeg = Math.atan2(-negSp, cp) * DEG;
  const rollDeg = Math.atan2(m[1][0], m[1][1]) * DEG;
  return [yawDeg, pitchDeg, rollDeg];
}
