//! Golden math fixture generator for the panorama editor.
//!
//! Emits the JSON parity grids the frontend `src/workbench/renderer/math/` port
//! asserts against (f64 tolerance) from the engine's own functions:
//!
//! - `world_direction_for_output_with_editor_f64` (all 13 projections ×
//!   compression × view offsets × crop; `render/warp.rs`),
//! - `bearing_from_pixel_for_editor_base` (the picking inverse; `None`
//!   serialized as `null`),
//! - `project_world_dir_to_pixel` + `bearing_from_pixel` (radtan lens incl.
//!   strong k1, the ADR-0022 equidistant-fisheye sets, and the pinhole
//!   fallback; `lens/model.rs`),
//! - `yaw_pitch_deg_for_world_dir`, `rotation_matrix_from_yaw_pitch_roll_deg`.
//!
//! Regenerate with:
//! `cargo run -p aurastitch-tests --bin pe-math-fixtures`
//! (writes
//! `crates/aurastitch-tauri/src/workbench/renderer/math/golden/pe-math-fixtures.json`).
//!
//! The committed file is freshness-gated by the `pe_math_fixtures_fresh`
//! unit test in this bin (runs in the regular `cargo test -p
//! aurastitch-tests` CI job), so the file cannot drift from the engine.

use aurastitch_core::panorama::{CropRect, EditorState, ProjectionSettingsV1};
use aurastitch_core::render::{
    bearing_from_pixel, bearing_from_pixel_for_editor_base, project_world_dir_to_pixel,
    world_direction_for_output_with_editor_f64,
};
use aurastitch_core::types::{CameraPose, Projection};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;

const FIXTURE_REL_PATH: &str =
    "../aurastitch-tauri/src/workbench/renderer/math/golden/pe-math-fixtures.json";

const ALL_PROJECTIONS: [Projection; 13] = [
    Projection::Spherical,
    Projection::Cylindrical,
    Projection::Mercator,
    Projection::TransverseEquirectangular,
    Projection::TransverseCylindrical,
    Projection::TransverseMercator,
    Projection::Rectilinear,
    Projection::CircularFisheye,
    Projection::FullframeFisheye,
    Projection::Vedutismo,
    Projection::TransverseVedutismo,
    Projection::Stereographic,
    Projection::StereographicDown,
];

fn projection_id(p: Projection) -> &'static str {
    match p {
        Projection::Spherical => "spherical",
        Projection::Cylindrical => "cylindrical",
        Projection::Mercator => "mercator",
        Projection::TransverseEquirectangular => "transverse_equirectangular",
        Projection::TransverseCylindrical => "transverse_cylindrical",
        Projection::TransverseMercator => "transverse_mercator",
        Projection::Rectilinear => "rectilinear",
        Projection::CircularFisheye => "circular_fisheye",
        Projection::FullframeFisheye => "fullframe_fisheye",
        Projection::Vedutismo => "vedutismo",
        Projection::TransverseVedutismo => "transverse_vedutismo",
        Projection::Stereographic => "stereographic",
        Projection::StereographicDown => "stereographic_down",
    }
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if !n.is_finite() || n <= 0.0 {
        return [0.0, 0.0, 1.0];
    }
    [v[0] / n, v[1] / n, v[2] / n]
}

/// Editor configurations exercised per projection: (settings, base size,
/// view offsets, rect hfov, optional crop).
struct EditorCase {
    name: &'static str,
    settings: ProjectionSettingsV1,
    base_w: u32,
    base_h: u32,
    off_u: f64,
    off_v: f64,
    rect_hfov: f64,
    crop: Option<CropRect>,
}

fn editor_cases() -> Vec<EditorCase> {
    vec![
        EditorCase {
            name: "default",
            settings: ProjectionSettingsV1::default(),
            base_w: 512,
            base_h: 256,
            off_u: 0.0,
            off_v: 0.0,
            rect_hfov: 90.0,
            crop: None,
        },
        EditorCase {
            name: "compressed",
            settings: ProjectionSettingsV1 {
                equirectangular_compression: 0.5,
                cylindrical_compression: 0.25,
                mercator_compression: 0.75,
                vedutismo_compression: 0.3,
            },
            base_w: 512,
            base_h: 256,
            off_u: 0.0,
            off_v: 0.0,
            rect_hfov: 90.0,
            crop: None,
        },
        EditorCase {
            name: "max-compression",
            settings: ProjectionSettingsV1 {
                equirectangular_compression: 1.0,
                cylindrical_compression: 1.0,
                mercator_compression: 1.0,
                vedutismo_compression: 1.0,
            },
            base_w: 512,
            base_h: 256,
            off_u: 0.0,
            off_v: 0.0,
            rect_hfov: 90.0,
            crop: None,
        },
        EditorCase {
            name: "offsets",
            settings: ProjectionSettingsV1::default(),
            base_w: 512,
            base_h: 256,
            off_u: 0.125,
            off_v: -0.0625,
            rect_hfov: 90.0,
            crop: None,
        },
        EditorCase {
            name: "wide-rect",
            settings: ProjectionSettingsV1::default(),
            base_w: 640,
            base_h: 384,
            off_u: 0.0,
            off_v: 0.0,
            rect_hfov: 120.0,
            crop: None,
        },
        EditorCase {
            name: "cropped",
            settings: ProjectionSettingsV1 {
                equirectangular_compression: 0.4,
                ..ProjectionSettingsV1::default()
            },
            base_w: 512,
            base_h: 256,
            off_u: 0.0,
            off_v: 0.0,
            rect_hfov: 100.0,
            crop: Some(CropRect {
                x: 48,
                y: 32,
                width: 320,
                height: 192,
            }),
        },
    ]
}

fn editor_for(case: &EditorCase, projection: Projection) -> EditorState {
    EditorState {
        global_yaw_deg: 0.0,
        global_pitch_deg: 0.0,
        global_roll_deg: 0.0,
        projection,
        projection_settings: case.settings.clone(),
        crop_rect: case.crop,
        view_offset_u: case.off_u,
        view_offset_v: case.off_v,
        output_width: case.base_w,
        output_height: case.base_h,
        rectilinear_hfov_deg: Some(case.rect_hfov),
    }
}

/// Sample points in output space. For cropped cases the points are in
/// cropped-output coordinates (the public wrapper adds the crop offset).
fn sample_points(case: &EditorCase) -> Vec<(f64, f64)> {
    let (w, h) = case
        .crop
        .map_or((case.base_w as f64, case.base_h as f64), |r| {
            (r.width as f64, r.height as f64)
        });
    let mut pts = Vec::new();
    for fy in [0.0, 0.17, 0.5, 0.83, 1.0] {
        for fx in [0.0, 0.13, 0.5, 0.77, 1.0] {
            pts.push((fx * (w - 1.0), fy * (h - 1.0)));
        }
    }
    pts.push(((w - 1.0) * 0.5, (h - 1.0) * 0.5));
    pts
}

fn build_fixture() -> Value {
    let identity = nalgebra::Matrix3::identity();
    let mut world_dir = Vec::new();
    let mut pick = Vec::new();

    for case in editor_cases() {
        for projection in ALL_PROJECTIONS {
            let editor = editor_for(&case, projection);
            for (x, y) in sample_points(&case) {
                let (crop_x, crop_y) = case.crop.map_or((0.0, 0.0), |r| (r.x as f64, r.y as f64));
                let dir = normalize(
                    world_direction_for_output_with_editor_f64(&editor, &identity, x, y).into(),
                );
                world_dir.push(json!({
                    "case": case.name,
                    "projection": projection_id(projection),
                    "x": x,
                    "y": y,
                    "dir": dir,
                }));
                // Picking inverse on the same grid (engine roundtrip is
                // 1e-6-tested in warp.rs; here we pin the TS port). Points on
                // the horizontal seam of a wrapping projection are excluded:
                // u=1.0 wraps to u≈0 on the way back (seam discontinuity, the
                // engine's own roundtrip test samples interior points only).
                let back = bearing_from_pixel_for_editor_base(
                    &editor,
                    nalgebra::Vector3::new(dir[0], dir[1], dir[2]),
                );
                // Interior points only (the same conditioning rule as the
                // engine's own roundtrip test): seam columns (u=0/1 on
                // wrapping projections) and poles (atan2 of ~1e-33 noise) are
                // documented discontinuities of the inverse map, not parity
                // targets.
                let u_base = (x + crop_x) / ((case.base_w.max(2) - 1) as f64);
                let v_base = (y + crop_y) / ((case.base_h.max(2) - 1) as f64);
                let interior = (0.02..0.98).contains(&u_base) && (0.02..0.98).contains(&v_base);
                let roundtrip_ok = interior
                    && back.is_some_and(|(bu, bv)| {
                        let dx = bu - (x + crop_x);
                        let dy = bv - (y + crop_y);
                        (dx * dx + dy * dy).sqrt() < 1e-3
                    });
                if roundtrip_ok {
                    pick.push(json!({
                        "case": case.name,
                        "projection": projection_id(projection),
                        "x": x,
                        "y": y,
                        "uv": back.map(|(u, v)| [u, v]),
                    }));
                }
            }
        }
    }

    // Lens grids: radtan coefficient sets including strong k1 + tangential,
    // plus the pinhole fallback via `lens: None`. The ADR-0022 fisheye sets
    // (appended after the legacy sets so existing entries stay byte-stable)
    // pin the equidistant dispatch: circular 180° without and with the
    // angle-domain radtan polynomial, and a full-frame 210° (covers the
    // format/circle semantics and past-90° bearings on the pixel→bearing
    // direction; the wrapper's behind-camera cull bounds the other one).
    let fisheye_c180_kp = {
        let mut p = aurastitch_core::lens::LensParams::from_fisheye_circle(
            640,
            480,
            aurastitch_core::lens::FisheyeCircleParams {
                format: aurastitch_core::lens::FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
        );
        p.k1 = -0.12;
        p.k2 = 0.03;
        p.p1 = 0.001;
        p.p2 = -0.002;
        p
    };
    let lens_sets: Vec<(&str, Option<aurastitch_core::lens::LensParams>)> = vec![
        ("pinhole", None),
        (
            "mild",
            Some(aurastitch_core::lens::LensParams {
                fx: 800.0,
                fy: 801.0,
                cx: 320.0,
                cy: 240.0,
                k1: -0.12,
                k2: 0.03,
                k3: 0.0,
                p1: 0.001,
                p2: -0.002,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            }),
        ),
        (
            "strong-k1",
            Some(aurastitch_core::lens::LensParams {
                fx: 420.0,
                fy: 418.5,
                cx: 399.5,
                cy: 299.5,
                k1: -0.45,
                k2: 0.21,
                k3: -0.05,
                p1: 0.004,
                p2: -0.006,
                ..aurastitch_core::lens::LensParams::from_image_size_default(1, 1)
            }),
        ),
        (
            "fisheye-c180",
            Some(aurastitch_core::lens::LensParams::from_fisheye_circle(
                640,
                480,
                aurastitch_core::lens::FisheyeCircleParams {
                    format: aurastitch_core::lens::FisheyeFormat::Circular,
                    fov_deg: 180.0,
                    fisheye_factor: 0.0,
                },
            )),
        ),
        ("fisheye-c180-kp", Some(fisheye_c180_kp)),
        (
            "fisheye-ff210",
            Some(aurastitch_core::lens::LensParams::from_fisheye_circle(
                640,
                480,
                aurastitch_core::lens::FisheyeCircleParams {
                    format: aurastitch_core::lens::FisheyeFormat::Fullframe,
                    fov_deg: 210.0,
                    fisheye_factor: 0.0,
                },
            )),
        ),
    ];
    let mut lens = Vec::new();
    for (name, params) in lens_sets {
        let rot = nalgebra::Matrix3::identity();
        let cam = CameraPose {
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            focal_length_px: 800.0,
            lens: params,
            ca: None,
            translation: None,
        };
        let (w, h) = (640u32, 480u32);
        for (bx, by) in [
            (320.0, 240.0),
            (100.0, 120.0),
            (500.0, 300.0),
            (10.0, 10.0),
            (630.0, 470.0),
        ] {
            let bearing = bearing_from_pixel(&cam, w, h, bx, by).ok();
            lens.push(json!({
                "lens": name,
                "kind": "pixel_to_bearing",
                "x": bx,
                "y": by,
                "bearing": bearing.map(|b| [b.x, b.y, b.z]),
            }));
            if let Some(b) = bearing {
                let px = project_world_dir_to_pixel(&rot, &cam, w, h, b, "z");
                lens.push(json!({
                    "lens": name,
                    "kind": "bearing_to_pixel",
                    "bearing": [b.x, b.y, b.z],
                    "px": px.map(|(u, v)| [u, v]),
                }));
            }
        }
        // Viewpoint-correction ray/plane case (translation on z).
        let mut cam_vp = cam.clone();
        cam_vp.translation = Some([0.02, -0.01, 0.015]);
        for dir in [[0.0f64, 0.0, 1.0], [0.3, -0.2, 0.9], [-0.5, 0.4, 0.75]] {
            let d = normalize(dir);
            let px = project_world_dir_to_pixel(&rot, &cam_vp, w, h, d.into(), "z");
            lens.push(json!({
                "lens": name,
                "kind": "viewpoint_bearing_to_pixel",
                "bearing": d,
                "px": px.map(|(u, v)| [u, v]),
            }));
        }
    }

    let mut yaw_pitch = Vec::new();
    for dir in [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.5, 0.5, 0.5],
        [-0.3, -0.8, 0.2],
        [0.0, -1.0, 1e-9],
    ] {
        let d = normalize(dir);
        let (yaw, pitch) = aurastitch_core::panorama::yaw_pitch_deg_for_world_dir(d);
        yaw_pitch.push(json!({ "dir": d, "yaw": yaw, "pitch": pitch }));
    }

    let mut rotation = Vec::new();
    for (yaw, pitch, roll) in [
        (0.0, 0.0, 0.0),
        (30.0, -15.0, 7.5),
        (-170.0, 89.9, 45.0),
        (12.5, 0.0, -80.0),
    ] {
        let m =
            aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(yaw, pitch, roll);
        rotation.push(json!({
            "yaw": yaw,
            "pitch": pitch,
            "roll": roll,
            "matrix": [
                [m[(0, 0)], m[(0, 1)], m[(0, 2)]],
                [m[(1, 0)], m[(1, 1)], m[(1, 2)]],
                [m[(2, 0)], m[(2, 1)], m[(2, 2)]],
            ],
        }));
    }

    json!({
        "version": 1,
        "world_dir": world_dir,
        "pick": pick,
        "lens": lens,
        "yaw_pitch": yaw_pitch,
        "rotation": rotation,
    })
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE_REL_PATH)
}

fn main() {
    let value = build_fixture();
    let path = fixture_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let body = serde_json::to_string_pretty(&value).expect("serialize fixture");
    fs::write(&path, body + "\n").expect("write fixture");
    println!("wrote {}", path.display());
}

/// Freshness gate: the committed frontend fixture must
/// be exactly what the engine functions generate. Runs in the regular
/// `cargo test -p aurastitch-tests` CI job — regenerate with
/// `cargo run -p aurastitch-tests --bin pe-math-fixtures` after any engine
/// math change and commit the updated file together with the change.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pe_math_fixtures_fresh() {
        let committed = fs::read_to_string(fixture_path())
            .expect("committed pe-math-fixtures.json is missing — run `cargo run -p aurastitch-tests --bin pe-math-fixtures`");
        let committed: serde_json::Value = serde_json::from_str(&committed).expect("parse");
        // Through text, so that both sides carry the same number types.
        let fresh = serde_json::to_string(&build_fixture()).expect("serialize");
        let fresh: serde_json::Value = serde_json::from_str(&fresh).expect("parse");
        if let Some(diff) = difference(&committed, &fresh, "$") {
            panic!(
                "pe-math-fixtures.json is stale ({diff}): regenerate with `cargo run -p aurastitch-tests --bin pe-math-fixtures`"
            );
        }
    }

    /// First difference between two documents. Numbers may differ by 1e-9
    /// (relative above 1): the last bits depend on the platform's maths library.
    fn difference(a: &serde_json::Value, b: &serde_json::Value, at: &str) -> Option<String> {
        use serde_json::Value;
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => {
                let (x, y) = (x.as_f64()?, y.as_f64()?);
                let tolerance = 1e-9 * x.abs().max(1.0);
                ((x - y).abs() > tolerance).then(|| format!("{at}: {x} != {y}"))
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (x, y))| difference(x, y, &format!("{at}[{i}]"))),
            (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => x
                .iter()
                .find_map(|(key, x)| difference(x, &y[key], &format!("{at}.{key}"))),
            _ => (a != b).then(|| format!("{at} differs")),
        }
    }
}
