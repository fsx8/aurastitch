use serde::{Deserialize, Serialize};

/// RGB primaries supported for output profiles.
///
/// BT.709, Display P3 and Rec.2020 are D65-based. The ACES spaces use the
/// ACES white point (~D60). ICC embedding adapts to the ICC PCS (D50) via
/// Bradford adaptation from each space's native white.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputPrimaries {
    Bt709,
    DisplayP3,
    Rec2020,
    /// ACEScg (AP1 primaries, scene-linear per Academy S-2014-004).
    #[serde(rename = "aces_cg")]
    AcesCg,
    /// ACES2065-1 (AP0 primaries; Academy S-2013-001 / SMPTE ST 2065-1).
    #[serde(rename = "aces2065_1")]
    Aces2065_1,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromaticitiesF64 {
    pub red: (f64, f64),
    pub green: (f64, f64),
    pub blue: (f64, f64),
    pub white: (f64, f64),
}

/// Primaries chromaticities for an output space.
///
/// Despite the historical name, the white point follows the space: D65 for
/// BT.709/Display P3/Rec.2020, the ACES white (~D60) for the ACES variants.
pub fn chromaticities_d65(p: OutputPrimaries) -> ChromaticitiesF64 {
    match p {
        // sRGB / BT.709 (D65)
        OutputPrimaries::Bt709 => ChromaticitiesF64 {
            red: (0.64, 0.33),
            green: (0.30, 0.60),
            blue: (0.15, 0.06),
            white: (0.3127, 0.3290),
        },
        // Display P3 (D65)
        OutputPrimaries::DisplayP3 => ChromaticitiesF64 {
            red: (0.68, 0.32),
            green: (0.265, 0.690),
            blue: (0.150, 0.060),
            white: (0.3127, 0.3290),
        },
        // Rec.2020 (D65)
        OutputPrimaries::Rec2020 => ChromaticitiesF64 {
            red: (0.708, 0.292),
            green: (0.170, 0.797),
            blue: (0.131, 0.046),
            white: (0.3127, 0.3290),
        },
        // ACEScg: AP1 primaries, ACES white (~D60). Academy S-2014-004.
        OutputPrimaries::AcesCg => ChromaticitiesF64 {
            red: (0.713, 0.293),
            green: (0.165, 0.830),
            blue: (0.128, 0.044),
            white: (0.32168, 0.33767),
        },
        // ACES2065-1: AP0 primaries, ACES white (~D60). Academy S-2013-001
        // (SMPTE ST 2065-1).
        OutputPrimaries::Aces2065_1 => ChromaticitiesF64 {
            red: (0.7347, 0.2653),
            green: (0.0000, 1.0000),
            blue: (0.0001, -0.0770),
            white: (0.32168, 0.33767),
        },
    }
}

fn xy_to_xyz_y1(xy: (f64, f64)) -> [f64; 3] {
    let (x, y) = xy;
    // y may legitimately be negative: the AP0 blue primary sits below the
    // spectral locus (y = -0.0770 per Academy S-2013-001). Only an exactly
    // zero y would make the XYZ normalization undefined.
    assert!(y != 0.0, "chromaticity y must be non-zero");
    let z = (1.0 - x - y) / y;
    [x / y, 1.0, z]
}

/// Native white point of an output space in XYZ (Y = 1).
fn white_point_xyz(p: OutputPrimaries) -> [f64; 3] {
    match p {
        // All BT.709/Display P3/Rec.2020 profiles use D65. Use the standard
        // D65 XYZ value (Y = 1) rather than deriving it from rounded xy
        // chromaticities. This keeps the sRGB/BT.709 matrices aligned with
        // common references.
        OutputPrimaries::Bt709 | OutputPrimaries::DisplayP3 | OutputPrimaries::Rec2020 => {
            [0.95047, 1.0, 1.08883]
        }
        // ACES white (~D60), derived from the published ACES white
        // chromaticity (0.32168, 0.33767); reproduces the ACES white XYZ
        // (0.952646, 1.0, 1.008825) used by the Academy matrices.
        OutputPrimaries::AcesCg | OutputPrimaries::Aces2065_1 => {
            xy_to_xyz_y1(chromaticities_d65(p).white)
        }
    }
}

/// RGB -> XYZ matrix for the given primaries in the primaries' native white
/// point (D65 for BT.709/Display P3/Rec.2020, ACES white ~D60 for the ACES
/// spaces).
///
/// This is computed from chromaticities using the standard normalization step.
pub fn rgb_to_xyz_d65(p: OutputPrimaries) -> [[f64; 3]; 3] {
    let c = chromaticities_d65(p);
    let xr = xy_to_xyz_y1(c.red);
    let xg = xy_to_xyz_y1(c.green);
    let xb = xy_to_xyz_y1(c.blue);

    let m = nalgebra::Matrix3::new(
        xr[0], xg[0], xb[0], xr[1], xg[1], xb[1], xr[2], xg[2], xb[2],
    );

    let w = white_point_xyz(p);
    let w = nalgebra::Vector3::new(w[0], w[1], w[2]);
    let s = m
        .try_inverse()
        .expect("primaries matrix should be invertible")
        * w;

    let ms = m * nalgebra::Matrix3::from_diagonal(&s);
    [
        [ms[(0, 0)], ms[(0, 1)], ms[(0, 2)]],
        [ms[(1, 0)], ms[(1, 1)], ms[(1, 2)]],
        [ms[(2, 0)], ms[(2, 1)], ms[(2, 2)]],
    ]
}

pub fn xyz_to_rgb_d65(p: OutputPrimaries) -> [[f64; 3]; 3] {
    let m = rgb_to_xyz_d65(p);
    let n = nalgebra::Matrix3::new(
        m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2],
    );
    let inv = n
        .try_inverse()
        .expect("primaries matrix should be invertible");
    [
        [inv[(0, 0)], inv[(0, 1)], inv[(0, 2)]],
        [inv[(1, 0)], inv[(1, 1)], inv[(1, 2)]],
        [inv[(2, 0)], inv[(2, 1)], inv[(2, 2)]],
    ]
}

pub fn convert_rgb_matrix_d65(from: OutputPrimaries, to: OutputPrimaries) -> [[f64; 3]; 3] {
    if from == to {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let rgb_to_xyz = rgb_to_xyz_d65(from);
    let xyz_to_rgb = xyz_to_rgb_d65(to);
    let a = nalgebra::Matrix3::new(
        xyz_to_rgb[0][0],
        xyz_to_rgb[0][1],
        xyz_to_rgb[0][2],
        xyz_to_rgb[1][0],
        xyz_to_rgb[1][1],
        xyz_to_rgb[1][2],
        xyz_to_rgb[2][0],
        xyz_to_rgb[2][1],
        xyz_to_rgb[2][2],
    );
    let b = nalgebra::Matrix3::new(
        rgb_to_xyz[0][0],
        rgb_to_xyz[0][1],
        rgb_to_xyz[0][2],
        rgb_to_xyz[1][0],
        rgb_to_xyz[1][1],
        rgb_to_xyz[1][2],
        rgb_to_xyz[2][0],
        rgb_to_xyz[2][1],
        rgb_to_xyz[2][2],
    );

    // When the two spaces do not share a white point (e.g. the D65 working
    // space converted into an ACES output space), insert the Bradford
    // chromatic adaptation BETWEEN the two matrices — it operates in XYZ, so
    // it must be applied to the RGB->XYZ leg (`a * (adapt * b)`), not to the
    // final RGB->RGB product. Identical whites skip the extra matrix multiply,
    // keeping the historical D65-only results bit-identical.
    let white_from = white_point_xyz(from);
    let white_to = white_point_xyz(to);
    let m = if white_from == white_to {
        a * b
    } else {
        let adapt = bradford_adaptation_matrix(white_from, white_to);
        let am = nalgebra::Matrix3::new(
            adapt[0][0],
            adapt[0][1],
            adapt[0][2],
            adapt[1][0],
            adapt[1][1],
            adapt[1][2],
            adapt[2][0],
            adapt[2][1],
            adapt[2][2],
        );
        a * (am * b)
    };

    [
        [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
        [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
        [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
    ]
}

fn bradford_xyz_to_lms() -> nalgebra::Matrix3<f64> {
    nalgebra::Matrix3::new(
        0.8951, 0.2664, -0.1614, -0.7502, 1.7135, 0.0367, 0.0389, -0.0685, 1.0296,
    )
}

fn bradford_lms_to_xyz() -> nalgebra::Matrix3<f64> {
    // Compute the inverse from the exact matrix constants above.
    // This avoids tiny inconsistencies from mixing rounded constants.
    bradford_xyz_to_lms()
        .try_inverse()
        .expect("Bradford matrix should be invertible")
}

/// Standard ICC PCS (D50) white point in XYZ (Y = 1).
fn icc_d50_white_xyz() -> [f64; 3] {
    [0.964202880859375, 1.0, 0.8249053955078125]
}

/// Bradford chromatic-adaptation matrix converting XYZ values from one white
/// point to another.
pub fn bradford_adaptation_matrix(
    from_white_xyz: [f64; 3],
    to_white_xyz: [f64; 3],
) -> [[f64; 3]; 3] {
    let from = nalgebra::Vector3::new(from_white_xyz[0], from_white_xyz[1], from_white_xyz[2]);
    let to = nalgebra::Vector3::new(to_white_xyz[0], to_white_xyz[1], to_white_xyz[2]);

    let m = bradford_xyz_to_lms();
    let mi = bradford_lms_to_xyz();
    let lms_from = m * from;
    let lms_to = m * to;
    let s = nalgebra::Matrix3::from_diagonal(&nalgebra::Vector3::new(
        lms_to.x / lms_from.x,
        lms_to.y / lms_from.y,
        lms_to.z / lms_from.z,
    ));
    let a = mi * s * m;
    [
        [a[(0, 0)], a[(0, 1)], a[(0, 2)]],
        [a[(1, 0)], a[(1, 1)], a[(1, 2)]],
        [a[(2, 0)], a[(2, 1)], a[(2, 2)]],
    ]
}

/// Bradford adaptation matrix converting XYZ(D65) -> XYZ(D50).
pub fn bradford_d65_to_d50() -> [[f64; 3]; 3] {
    // Standard illuminants in XYZ (Y = 1).
    bradford_adaptation_matrix([0.95047, 1.0, 1.08883], icc_d50_white_xyz())
}

/// RGB -> XYZ matrix adapted into ICC PCS space (D50).
///
/// The primaries' native white (D65, or the ACES white for the ACES spaces) is
/// Bradford-adapted to the D50 PCS white.
pub fn icc_adaptation_matrix(p: OutputPrimaries) -> [[f64; 3]; 3] {
    bradford_adaptation_matrix(white_point_xyz(p), icc_d50_white_xyz())
}

pub fn rgb_to_xyz_d50_for_icc(p: OutputPrimaries) -> [[f64; 3]; 3] {
    let m = rgb_to_xyz_d65(p);
    let a = icc_adaptation_matrix(p);
    let am = nalgebra::Matrix3::new(
        a[0][0], a[0][1], a[0][2], a[1][0], a[1][1], a[1][2], a[2][0], a[2][1], a[2][2],
    );
    let rm = nalgebra::Matrix3::new(
        m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2],
    );
    let out = am * rm;
    [
        [out[(0, 0)], out[(0, 1)], out[(0, 2)]],
        [out[(1, 0)], out[(1, 1)], out[(1, 2)]],
        [out[(2, 0)], out[(2, 1)], out[(2, 2)]],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;

    #[test]
    fn srgb_d50_matrix_matches_known_reference() {
        // Reference (Bradford adapted) sRGB -> XYZ(D50).
        // This matches the values used in the existing DNG tags and monitor ICC fixture.
        let m = rgb_to_xyz_d50_for_icc(OutputPrimaries::Bt709);
        assert_relative_eq!(m[0][0], 0.436_074_7, epsilon = 1e-4);
        assert_relative_eq!(m[0][1], 0.385_064_9, epsilon = 1e-4);
        assert_relative_eq!(m[0][2], 0.143_080_4, epsilon = 1e-4);
        assert_relative_eq!(m[1][0], 0.222_504_5, epsilon = 1e-4);
        assert_relative_eq!(m[1][1], 0.716_878_6, epsilon = 1e-4);
        assert_relative_eq!(m[1][2], 0.060_616_9, epsilon = 1e-4);
        assert_relative_eq!(m[2][0], 0.013_932_2, epsilon = 1e-4);
        assert_relative_eq!(m[2][1], 0.097_104_5, epsilon = 1e-4);
        assert_relative_eq!(m[2][2], 0.713_899_35, epsilon = 1e-4);
    }

    #[test]
    fn conversion_matrix_is_identity_for_same_space() {
        let m = convert_rgb_matrix_d65(OutputPrimaries::Bt709, OutputPrimaries::Bt709);
        assert_eq!(m, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
    }

    #[test]
    fn aces_primaries_match_published_spec_values() {
        // Academy S-2014-004 (ACEScg / AP1) and S-2013-001 (ACES2065-1 / AP0).
        let ap1 = chromaticities_d65(OutputPrimaries::AcesCg);
        assert_eq!(ap1.red, (0.713, 0.293));
        assert_eq!(ap1.green, (0.165, 0.830));
        assert_eq!(ap1.blue, (0.128, 0.044));
        let ap0 = chromaticities_d65(OutputPrimaries::Aces2065_1);
        assert_eq!(ap0.red, (0.7347, 0.2653));
        assert_eq!(ap0.green, (0.0, 1.0));
        assert_eq!(ap0.blue, (0.0001, -0.0770));
        for c in [ap1, ap0] {
            assert_eq!(c.white, (0.32168, 0.33767), "ACES white point");
        }
    }

    #[test]
    fn aces_rgb_to_xyz_matrices_match_academy_published_values() {
        // Academy-published matrices (see colour-science AP0_TO_XYZ_MATRIX /
        // AP1_TO_XYZ_MATRIX); our matrices derive from the same published
        // chromaticities and agree to ~1e-7.
        let ap0 = rgb_to_xyz_d65(OutputPrimaries::Aces2065_1);
        assert_relative_eq!(ap0[0][0], 0.952552392, epsilon = 1e-6);
        assert_relative_eq!(ap0[1][0], 0.343966450, epsilon = 1e-6);
        assert_relative_eq!(ap0[1][1], 0.728166097, epsilon = 1e-6);
        assert_relative_eq!(ap0[2][2], 1.008825184, epsilon = 1e-6);
        // Column sums reproduce the ACES white XYZ (Y = 1).
        let white_x: f64 = ap0[0].iter().sum();
        let white_z: f64 = ap0[2].iter().sum();
        assert_relative_eq!(white_x, 0.952646075, epsilon = 1e-6);
        assert_relative_eq!(white_z, 1.008825184, epsilon = 1e-6);

        let ap1 = rgb_to_xyz_d65(OutputPrimaries::AcesCg);
        assert_relative_eq!(ap1[0][0], 0.662454181, epsilon = 1e-6);
        assert_relative_eq!(ap1[0][1], 0.134004206, epsilon = 1e-6);
        assert_relative_eq!(ap1[1][0], 0.272228717, epsilon = 1e-6);
        assert_relative_eq!(ap1[1][1], 0.674081766, epsilon = 1e-6);
        assert_relative_eq!(ap1[2][0], -0.005574649, epsilon = 1e-6);
        assert_relative_eq!(ap1[2][2], 1.010339100, epsilon = 1e-6);
    }

    #[test]
    fn conversion_to_aces_keeps_neutrals_neutral() {
        // A D65-white neutral expressed in working-space RGB must convert to
        // an ACES-white neutral in the output RGB; that only holds when the
        // Bradford adaptation is embedded in the conversion matrix (without
        // it, the D65 white would land off-neutral in the ACES space).
        fn apply3(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
            [
                m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
                m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
                m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
            ]
        }
        let white65 = [0.95047, 1.0, 1.08883];
        let neutral_in = apply3(xyz_to_rgb_d65(OutputPrimaries::Bt709), white65);
        for to in [OutputPrimaries::AcesCg, OutputPrimaries::Aces2065_1] {
            let m = convert_rgb_matrix_d65(OutputPrimaries::Bt709, to);
            let got = apply3(m, neutral_in);
            let want = apply3(xyz_to_rgb_d65(to), white_point_xyz(to));
            for ch in 0..3 {
                assert_relative_eq!(got[ch], want[ch], epsilon = 1e-9);
            }
        }
    }

    #[test]
    fn output_primaries_serde_names() {
        assert_eq!(
            serde_json::to_string(&OutputPrimaries::AcesCg).unwrap(),
            "\"aces_cg\""
        );
        assert_eq!(
            serde_json::to_string(&OutputPrimaries::Aces2065_1).unwrap(),
            "\"aces2065_1\""
        );
        let back: OutputPrimaries = serde_json::from_str("\"aces_cg\"").unwrap();
        assert_eq!(back, OutputPrimaries::AcesCg);
        let back: OutputPrimaries = serde_json::from_str("\"aces2065_1\"").unwrap();
        assert_eq!(back, OutputPrimaries::Aces2065_1);
    }

    #[test]
    fn aces_d50_icc_matrices_match_independent_bradford_reference() {
        // Independent (Python, standard Bradford) reference values for the
        // D50-adapted ICC matrices: the ACES spaces must be adapted from the
        // ACES white, not from D65.
        let ap0 = rgb_to_xyz_d50_for_icc(OutputPrimaries::Aces2065_1);
        assert_relative_eq!(ap0[0][0], 0.99088509, epsilon = 1e-6);
        assert_relative_eq!(ap0[1][0], 0.36189512, epsilon = 1e-6);
        assert_relative_eq!(ap0[2][0], -0.00271332, epsilon = 1e-6);
        assert_relative_eq!(ap0[2][2], 0.81937137, epsilon = 1e-6);

        let ap1 = rgb_to_xyz_d50_for_icc(OutputPrimaries::AcesCg);
        assert_relative_eq!(ap1[0][0], 0.68987673, epsilon = 1e-6);
        assert_relative_eq!(ap1[1][0], 0.28451169, epsilon = 1e-6);
        assert_relative_eq!(ap1[2][2], 0.82094425, epsilon = 1e-6);
    }
}
