//! Shared Euler-angle ↔ rotation-matrix utilities (ADR-0006).
//!
//! Convention: the engine reference is
//! [`crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg`] — right-handed
//! world (+Z forward, +X right, +Y up), intrinsic yaw (Y axis) → pitch (X
//! axis) → roll (Z axis), i.e. `R = R_yaw * R_pitch * R_roll` with angles in
//! degrees.
//!
//! This module is pure math with no state and no rendering behavior. It backs
//! per-image pose editing (`project_set_image_pose`), the Image Parameters
//! display decomposition, and the TS mirror tested against the fixture
//! emitted by `examples/euler_fixture.rs` (consumed by
//! `crates/aurastitch-tauri/src/workbench/math/euler.test.ts`).
//!
//! It is deliberately separate from the `#[cfg(test)]`-only yaw-approximation
//! `compute_reprojection_error`, which must stay test-only.

/// 3x3 row-major rotation matrix (`m[row][col]`), the storage layout of
/// `CameraPose.rotation`.
pub type RotationMatrix3 = [[f64; 3]; 3];

/// Compose the rotation matrix for Euler angles in degrees.
///
/// Bit-for-bit the same convention as
/// [`crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg`] (which is kept
/// as-is; this array-based twin exists so pose code does not have to bridge
/// through `nalgebra` types).
pub fn rotation_matrix_from_yaw_pitch_roll_deg(
    yaw_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
) -> RotationMatrix3 {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sr, cr) = roll_deg.to_radians().sin_cos();

    // R = R_yaw(Y) * R_pitch(X) * R_roll(Z), expanded row-major.
    [
        [cy * cr + sy * sp * sr, -cy * sr + sy * sp * cr, sy * cp],
        [cp * sr, cp * cr, -sp],
        [-sy * cr + cy * sp * sr, sy * sr + cy * sp * cr, cy * cp],
    ]
}

/// Tolerance under which a rotation is treated as gimbal-locked
/// (cos(pitch) ≈ 0): yaw and roll become degenerate around the shared axis.
const GIMBAL_EPS: f64 = 1e-8;

/// Decompose a rotation matrix into `(yaw_deg, pitch_deg, roll_deg)` degrees.
///
/// Away from gimbal lock the result is unique in `(-180, 180]` yaw/roll and
/// `[-90, 90]` pitch, and recomposing with
/// [`rotation_matrix_from_yaw_pitch_roll_deg`] reproduces the input matrix
/// exactly (to f64 rounding).
///
/// At gimbal lock (pitch = ±90°) only the yaw−roll (pitch = +90°) or
/// yaw+roll (pitch = −90°) combination is determined by the matrix; this
/// decomposition pins `roll = 0` and solves yaw for the combination, which is
/// a valid (non-unique) decomposition — recomposition still reproduces the
/// input matrix.
pub fn yaw_pitch_roll_deg_from_rotation_matrix(m: &RotationMatrix3) -> (f64, f64, f64) {
    // R = R_yaw * R_pitch * R_roll gives R[1][2] = -sin(pitch) and
    // R[0][2] = sin(yaw)*cos(pitch), R[2][2] = cos(yaw)*cos(pitch),
    // R[1][0] = cos(pitch)*sin(roll), R[1][1] = cos(pitch)*cos(roll).
    let sy_cp = m[0][2];
    let cy_cp = m[2][2];
    let neg_sp = m[1][2];
    let sp = -neg_sp;
    let cp = (sy_cp * sy_cp + cy_cp * cy_cp).sqrt();

    if cp < GIMBAL_EPS {
        // Gimbal lock: cos(pitch) = 0. Only (yaw ∓ roll) is observable.
        // Pin roll = 0 and take yaw from the first row.
        let pitch_deg = sp.atan2(0.0).to_degrees();
        let yaw_deg = if sp > 0.0 {
            // pitch = +90: R[0][0] = cos(yaw - roll), R[0][1] = sin(yaw - roll).
            m[0][1].atan2(m[0][0])
        } else {
            // pitch = -90: R[0][0] = cos(yaw + roll), R[0][1] = -sin(yaw + roll).
            (-m[0][1]).atan2(m[0][0])
        };
        (yaw_deg.to_degrees(), pitch_deg, 0.0)
    } else {
        let yaw_deg = sy_cp.atan2(cy_cp);
        // R[1][2] = -sin(pitch): negate before atan2 so a positive matrix
        // entry R[1][2] means negative pitch.
        let pitch_deg = (-neg_sp).atan2(cp);
        let roll_deg = m[1][0].atan2(m[1][1]);
        (
            yaw_deg.to_degrees(),
            pitch_deg.to_degrees(),
            roll_deg.to_degrees(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_matrix_close(a: &RotationMatrix3, b: &RotationMatrix3, tol: f64, what: &str) {
        for (r, row) in a.iter().enumerate() {
            for (c, value) in row.iter().enumerate() {
                assert!(
                    (value - b[r][c]).abs() <= tol,
                    "{what}: [{r}][{c}] {} vs {} (tol {tol})",
                    value,
                    b[r][c]
                );
            }
        }
    }

    #[test]
    fn identity_angles_compose_to_identity() {
        let m = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 0.0);
        assert_matrix_close(
            &m,
            &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            1e-12,
            "identity",
        );
    }

    /// The reference composer in panorama.rs and this array twin must agree
    /// bit-for-bit on arbitrary angles.
    #[test]
    fn matches_panorama_reference_composer() {
        for yaw in [-179.5f64, -44.7375, 0.0, 9.7, 90.0, 179.9] {
            for pitch in [-89.9f64, -1.5, 0.0, 1.6, 44.0, 89.9] {
                for roll in [-180.0f64, -0.5, 0.0, 0.02, 88.0, 180.0] {
                    let reference: nalgebra::Matrix3<f64> =
                        crate::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
                    let m = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
                    assert_matrix_close(
                        &m,
                        &[
                            [reference[(0, 0)], reference[(0, 1)], reference[(0, 2)]],
                            [reference[(1, 0)], reference[(1, 1)], reference[(1, 2)]],
                            [reference[(2, 0)], reference[(2, 1)], reference[(2, 2)]],
                        ],
                        1e-15,
                        "reference parity",
                    );
                }
            }
        }
    }

    #[test]
    fn known_single_axis_rotations() {
        // Yaw +90: +Z (forward) rotates onto +X (right).
        let m = rotation_matrix_from_yaw_pitch_roll_deg(90.0, 0.0, 0.0);
        assert_matrix_close(
            &m,
            &[[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]],
            1e-12,
            "yaw 90",
        );

        // Pitch +90: +Z rotates onto -Y? R_pitch(X,+90) maps z -> (0, -1, 0)... verify
        // against the composer itself to keep the documented convention.
        let m = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 90.0, 0.0);
        assert_matrix_close(
            &m,
            &[[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]],
            1e-12,
            "pitch 90",
        );

        // Roll +90 rotates within the image plane.
        let m = rotation_matrix_from_yaw_pitch_roll_deg(0.0, 0.0, 90.0);
        assert_matrix_close(
            &m,
            &[[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            1e-12,
            "roll 90",
        );
    }

    #[test]
    fn round_trip_recovers_angles() {
        let cases = [
            (-44.7375, 1.4, -1.5),
            (-30.7, 2.0, -0.9),
            (9.7, 1.0, -0.6),
            (44.4, 1.5, 0.02),
            (0.0, 0.0, 0.0),
            (179.9, -30.0, 179.9),
            (-179.9, 30.0, -179.9),
            (12.5, 89.0, -77.0),
            (-12.5, -89.0, 77.0),
        ];
        for (yaw, pitch, roll) in cases {
            let m = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
            let (y2, p2, r2) = yaw_pitch_roll_deg_from_rotation_matrix(&m);
            assert!((y2 - yaw).abs() < 1e-9, "yaw {yaw} vs {y2}");
            assert!((p2 - pitch).abs() < 1e-9, "pitch {pitch} vs {p2}");
            assert!((r2 - roll).abs() < 1e-9, "roll {roll} vs {r2}");
        }
    }

    /// Gimbal-adjacent and gimbal-locked pitches: decomposition may move yaw
    /// into the roll channel, but recomposition must always reproduce the
    /// input matrix.
    #[test]
    fn round_trip_matrix_exact_at_gimbal_lock() {
        let cases = [
            (10.0, 89.999999, 20.0),
            (10.0, -89.999999, 20.0),
            (33.0, 90.0, -41.0),
            (33.0, -90.0, -41.0),
            (0.0, 90.0, 0.0),
            (180.0, -90.0, -180.0),
        ];
        for (yaw, pitch, roll) in cases {
            let m = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
            let (y2, p2, r2) = yaw_pitch_roll_deg_from_rotation_matrix(&m);
            let m2 = rotation_matrix_from_yaw_pitch_roll_deg(y2, p2, r2);
            assert_matrix_close(&m, &m2, 1e-9, "gimbal recomposition");
        }
    }

    /// Angles outside the canonical ranges normalize back onto the same
    /// rotation (recomposition equality, not angle equality).
    #[test]
    fn out_of_range_angles_recompose_equal() {
        for (yaw, pitch, roll) in [(400.0f64, 120.0, -200.0), (-400.0, -120.0, 540.0)] {
            let m = rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
            let (y2, p2, r2) = yaw_pitch_roll_deg_from_rotation_matrix(&m);
            let m2 = rotation_matrix_from_yaw_pitch_roll_deg(y2, p2, r2);
            assert_matrix_close(&m, &m2, 1e-9, "normalize recomposition");
        }
    }
}
