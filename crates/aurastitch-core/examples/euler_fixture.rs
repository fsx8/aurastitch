//! Emit the TS-mirror fixture for the Euler ↔ rotation-matrix utilities.
//!
//! Run from the repo root:
//! ```text
//! cargo run -p aurastitch-core --example euler_fixture > \
//!   ../aurastitch-tauri/src/workbench/math/euler-fixture.json
//! ```
//! (adjust the relative path; the canonical committed copy lives in the UI
//! crate). The committed output is tested by
//! `crates/aurastitch-tauri/src/workbench/math/euler.test.ts`.
//!
//! Angles serialize with Rust's shortest round-trip f64 formatting, so the
//! JSON parses losslessly in TS and the comparison tolerance only covers the
//! decomposition/recomposition arithmetic.
use std::io::Write;

fn main() {
    let cases: Vec<(f64, f64, f64)> = vec![
        // Representative pose-editing values (incl. the oracle 05 row 1).
        (-44.7375, 1.4, -1.5),
        (-30.7, 2.0, -0.9),
        (-13.4, 1.6, -1.2),
        (9.7, 1.0, -0.6),
        (29.7, 1.5, -0.5),
        (44.4, 1.5, 0.02),
        (0.0, 0.0, 0.0),
        (180.0, 0.0, -180.0),
        (-179.5, 44.0, 179.9),
        (12.5, 89.0, -77.0),
        (-12.5, -89.0, 77.0),
        // Gimbal-adjacent + gimbal-locked (decomposition pins roll = 0).
        (33.0, 90.0, -41.0),
        (33.0, -90.0, -41.0),
        (10.0, 89.999999, 20.0),
        (10.0, -89.999999, 20.0),
    ];

    let mut out = std::io::stdout();
    writeln!(out, "{{").unwrap();
    writeln!(out, "  \"convention\": \"R = R_yaw(Y) * R_pitch(X) * R_roll(Z), degrees, right-handed (+Z forward, +X right, +Y up); reference crates/aurastitch-core/src/panorama.rs rotation_matrix_from_yaw_pitch_roll_deg\",").unwrap();
    writeln!(out, "  \"gimbal_handling\": \"roll pinned to 0 at |cos(pitch)| < 1e-8; recomposition still exact\",").unwrap();
    writeln!(out, "  \"cases\": [").unwrap();
    for (i, &(yaw, pitch, roll)) in cases.iter().enumerate() {
        let m = aurastitch_core::euler::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
        let (y2, p2, r2) = aurastitch_core::euler::yaw_pitch_roll_deg_from_rotation_matrix(&m);
        let flat: Vec<String> = m.iter().flatten().map(|v| format!("{v}")).collect();
        let decomposed = format!("{y2}, {p2}, {r2}");
        let comma = if i + 1 < cases.len() { "," } else { "" };
        writeln!(
            out,
            "    {{ \"yaw\": {yaw}, \"pitch\": {pitch}, \"roll\": {roll}, \"matrix\": [{}], \"decomposed\": [{}], \"recomposable\": true }}{}",
            flat.join(", "),
            decomposed,
            comma
        )
        .unwrap();
    }
    writeln!(out, "  ]").unwrap();
    writeln!(out, "}}").unwrap();
}
