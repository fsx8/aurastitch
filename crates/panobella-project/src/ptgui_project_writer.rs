//! PTGui project write-back: an aligned Panobella project → a PTGui 12.27
//! project file (`.pts`, schema v33 JSON, `com.ptgui.project`).
//!
//! The inverse of [`crate::ptgui_pose_bridge`]: our solved poses (with the
//! editor's global rotation applied) become per-image `yaw`/`pitch`/`roll`
//! through the same convention mapping (`R = Ry(yaw)·Rx(−pitch)·Rz(−roll)`),
//! pixel focal lengths become millimeter lenses on a full-frame sensor
//! diagonal, control points are copied as PTGui's `[image, 0, x, y]`
//! endpoints (rounded: PTGui 12 rejects fractional coordinates), and the
//! editor framing becomes `panoramaparams`
//! (projection, field of view, `outputcrop` fractions). PTGui opens the file
//! with our alignment and framing as `hasbeenoptimized` and stitches it at
//! its optimum size, which our framing matches.
//!
//! Only facts with a verified mapping are written; everything else keeps
//! PTGui's factory defaults and is listed in [`PtGuiExportReport::notes`]:
//! Source masks are written as PTGui mask assets ([`crate::ptgui_mask`]).
//! Lenses: rectilinear and equidistant fisheye (circular / full-frame).
//! A manual white balance becomes each image's `photometric.whitepoint`
//! (`{"temperature": K}`, the form PTGui 12.27's editor saves; see
//! [`ptgui_whitepoints`]).
//! Radial `k1`/`k2` on pinhole lenses become PTGui `a`, `b`, `c` (a fitted
//! conversion, within 3 px anywhere in the frame).
//! Not written: `k3` and tangential distortion (a different polynomial family),
//! exposure values (PTGui re-optimizes them), white-balance tint,
//! viewpoint translations and view offsets.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;
use serde_json::{json, Value};

use panobella_core::control_points::ControlPoints;
use panobella_core::euler::RotationMatrix3;
use panobella_core::interop::pts_json;
use panobella_core::Projection;

use crate::PanobellaProjectV1;

/// Sensor diagonal written for every lens (full frame, mm). Only the ratio
/// focal / diagonal matters to PTGui's field of view.
pub const FULL_FRAME_DIAGONAL_MM: f64 = 43.266_615_305_567_875;

/// The PTGui schema version written (PTGui 12.27).
pub const PTGUI_WRITE_SCHEMA_VERSION: u32 = 33;

#[derive(Debug, Clone, Default)]
pub struct PtGuiExportOptions {
    /// Panorama file PTGui writes when it stitches the project (`""` lets
    /// PTGui choose its default name).
    pub output_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiExportReport {
    pub images: usize,
    pub lenses: usize,
    pub control_points: usize,
    pub projection: String,
    pub hfov_deg: f64,
    pub vfov_deg: f64,
    pub notes: Vec<String>,
}

fn matmul(a: &RotationMatrix3, b: &RotationMatrix3) -> RotationMatrix3 {
    let mut m = [[0.0; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

/// Inverse of [`crate::ptgui_pose_bridge::ptgui_ypr_to_rotation`]: PTGui
/// `(yaw, pitch, roll)` degrees for a world-from-camera rotation.
pub fn rotation_to_ptgui_ypr(m: &RotationMatrix3) -> (f64, f64, f64) {
    // m = Ry(c)·Rx(b)·Rz(a) with c = yaw, b = −pitch, a = −roll.
    // Third column = [sin c cos b, −sin b, cos c cos b].
    let b = (-m[1][2]).atan2(m[1][0].hypot(m[1][1]));
    let c = m[0][2].atan2(m[2][2]);
    // n = Ry(c)ᵀ·m = Rx(b)·Rz(a); its first row is [cos a, −sin a, 0].
    // At pitch ±90° any `c` works and `a` absorbs it.
    let (sc, cc) = c.sin_cos();
    let n00 = cc * m[0][0] - sc * m[2][0];
    let n01 = cc * m[0][1] - sc * m[2][1];
    let a = (-n01).atan2(n00);
    (c.to_degrees(), -b.to_degrees(), -a.to_degrees())
}

fn ptgui_projection(
    editor: &panobella_core::panorama::EditorState,
) -> anyhow::Result<(&'static str, f64, f64)> {
    let (w, h) = (
        f64::from(editor.output_width.max(1)),
        f64::from(editor.output_height.max(1)),
    );
    Ok(match editor.projection {
        Projection::Rectilinear => {
            let hfov = editor.rectilinear_hfov_deg_or_default();
            let vfov = 2.0 * ((hfov.to_radians() / 2.0).tan() * h / w).atan();
            ("rectilinear", hfov, vfov.to_degrees())
        }
        Projection::Cylindrical => (
            "cylindrical",
            360.0,
            (2.0 * (std::f64::consts::PI * h / w).atan()).to_degrees(),
        ),
        Projection::Spherical => ("equirectangular", 360.0, 180.0),
        other => anyhow::bail!(
            "PTGui write-back supports rectilinear, cylindrical and equirectangular panoramas (project uses {other:?})"
        ),
    })
}

fn file_format(format: &str) -> (&'static str, &'static str) {
    match format.trim().to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => ("jpeg", "u8"),
        "psd" => ("psd", "u8"),
        "psd16" => ("psd", "u16"),
        "psb" => ("psb", "u8"),
        "psb16" => ("psb", "u16"),
        "png16" | "tiff16" | "tiff" | "tif" | "jxl16" => ("tiff", "u16"),
        _ => ("tiff", "u8"),
    }
}

fn relative_or_absolute(path: &Path, base: &Path) -> String {
    let rel = path
        .strip_prefix(base)
        .map(|p| p.to_path_buf())
        .ok()
        .unwrap_or_else(|| path.to_path_buf());
    rel.to_string_lossy().replace('\\', "/")
}

/// A PTGui project: the document plus its `assets` (mask bitmaps), which
/// serialize as the document's last key in PTGui's key order.
#[derive(Debug, Clone)]
pub struct PtGuiDocument {
    pub json: Value,
    pub assets: Vec<crate::ptgui_mask::PtGuiAsset>,
}

impl PtGuiDocument {
    /// Pretty JSON text as PTGui writes it.
    pub fn to_text(&self) -> anyhow::Result<String> {
        crate::ptgui_mask::append_assets(&serde_json::to_string_pretty(&self.json)?, &self.assets)
    }
}

/// PTGui lens for a solved pose: projection, pixel focal, image-circle
/// radius (fisheye) and the radial `a`, `b`, `c` coefficients.
///
/// Pinhole poses are `rectilinear`; their radial `k1`/`k2` (the alignment's
/// global refinement) are converted by [`ptgui_radial_from_radtan`].
/// Equidistant fisheye poses (`r = f·θ`, fisheye factor 0, no radtan terms,
/// centred) map to PTGui's `circularfisheye` / `fullframefisheye`, whose
/// focal is the same physical value on the full-frame diagonal
/// (`r_mm = f_mm·θ`). Anything else (`k3`, tangential terms, a non-zero
/// fisheye factor, an off-centre principal point) has no verified PTGui
/// mapping and is refused.
fn lens_projection(
    id: u32,
    pose: &panobella_core::types::CameraPose,
    w: u32,
    h: u32,
) -> anyhow::Result<PtGuiLens> {
    use panobella_core::lens::{FisheyeFormat, LensModelKind};
    let Some(lens) = pose.lens else {
        return Ok(PtGuiLens::plain("rectilinear", pose.focal_length_px));
    };
    let unsupported = [lens.k3, lens.p1, lens.p2].iter().any(|k| k.abs() > 1e-12);
    anyhow::ensure!(
        !unsupported,
        "image {id}: k3 and tangential lens distortion are not written to PTGui (different polynomial family); only radial k1/k2 convert"
    );
    let radial = lens.k1.abs() > 1e-12 || lens.k2.abs() > 1e-12;
    anyhow::ensure!(
        !radial || lens.kind == LensModelKind::PinholeRadtan,
        "image {id}: lens distortion on a fisheye lens is not written to PTGui"
    );
    let centred = (lens.cx - (f64::from(w) - 1.0) * 0.5).abs() <= 0.5
        && (lens.cy - (f64::from(h) - 1.0) * 0.5).abs() <= 0.5;
    anyhow::ensure!(
        centred,
        "image {id}: off-centre principal point (PTGui lens shift) is not written"
    );
    anyhow::ensure!(
        (lens.fx - lens.fy).abs() <= 1e-6 * lens.fx.abs(),
        "image {id}: anisotropic focal (fx != fy) has no PTGui equivalent"
    );
    match lens.kind {
        LensModelKind::PinholeRadtan if radial => {
            let fit = ptgui_radial_from_radtan(lens.fx, lens.k1, lens.k2, w, h);
            anyhow::ensure!(
                fit.max_error_px <= MAX_RADIAL_FIT_ERROR_PX,
                "image {id}: radial distortion k1 {:.4} k2 {:.4} has no PTGui a/b/c equivalent within {MAX_RADIAL_FIT_ERROR_PX} px (best fit {:.2} px)",
                lens.k1,
                lens.k2,
                fit.max_error_px
            );
            Ok(PtGuiLens {
                projection: "rectilinear",
                focal_px: fit.focal_px,
                crop_circle_px: None,
                abc: fit.abc,
            })
        }
        LensModelKind::PinholeRadtan => Ok(PtGuiLens::plain("rectilinear", lens.fx)),
        LensModelKind::FisheyeEquidistant => {
            anyhow::ensure!(
                lens.fisheye.fisheye_factor.abs()
                    <= panobella_core::lens::model::FISHEYE_FACTOR_EQUIDISTANT_EPS,
                "image {id}: a non-zero fisheye factor is not written to PTGui"
            );
            Ok(PtGuiLens {
                projection: match lens.fisheye.format {
                    FisheyeFormat::Circular => "circularfisheye",
                    FisheyeFormat::Fullframe => "fullframefisheye",
                },
                focal_px: lens.fx,
                // Coverage ends at θ = fov/2: r = f·θ (equidistant).
                crop_circle_px: Some(lens.fx * (lens.fisheye.fov_deg * 0.5).to_radians()),
                abc: [0.0; 3],
            })
        }
    }
}

/// A lens as written to PTGui.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PtGuiLens {
    projection: &'static str,
    focal_px: f64,
    crop_circle_px: Option<f64>,
    abc: [f64; 3],
}

impl PtGuiLens {
    fn plain(projection: &'static str, focal_px: f64) -> Self {
        Self {
            projection,
            focal_px,
            crop_circle_px: None,
            abc: [0.0; 3],
        }
    }
}

/// Largest radial mismatch (source pixels, anywhere inside the frame) an
/// exported a/b/c lens may have against our k1/k2 lens. PTGui's cubic cannot
/// follow a strong `k2` exactly (a phone lens with `k1 0.13 k2 -0.2`,
/// fits to 2.2 px at the corner and well under a pixel inside); the export
/// marks a/b/c for re-optimization, so PTGui refines from there.
const MAX_RADIAL_FIT_ERROR_PX: f64 = 3.0;

/// PTGui radial coefficients fitted to a radtan `k1`/`k2` lens.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RadialFit {
    focal_px: f64,
    abc: [f64; 3],
    max_error_px: f64,
}

/// Fits PTGui's radial polynomial to our pinhole `k1`/`k2` lens.
///
/// Ours maps a ray at tangent `t` to the pixel radius
/// `f·t·(1 + k1·t² + k2·t⁴)`. PTGui (panotools) maps it to
/// `F·t·P(F·t/s)` with `P(u) = a·u³ + b·u² + c·u + d`, `d = 1 − a − b − c`
/// and `s` half the short side (the convention `docs/review/tools/
/// align_bench.py` uses to reproduce PTGui's own residuals). For a fixed
/// PTGui focal `F` the pixel-radius error is linear in `a`, `b`, `c`; `F` is
/// scanned around `f`. The fit covers the frame out to its corner.
fn ptgui_radial_from_radtan(f: f64, k1: f64, k2: f64, w: u32, h: u32) -> RadialFit {
    let s = f64::from(w.min(h)) * 0.5;
    let corner = f64::from(w).hypot(f64::from(h)) * 0.5;
    let ours = |t: f64| f * t * (1.0 + k1 * t * t + k2 * t.powi(4));
    // Tangent at which our lens reaches the corner: bracket it walking out
    // from the centre (a strong k2 folds back beyond the frame, so a fixed
    // outer bracket can sit past the fold), then bisect. A lens that folds
    // before the corner has no PTGui equivalent.
    let step = corner / f / 256.0;
    let mut hi = step;
    while ours(hi) < corner {
        if ours(hi + step) <= ours(hi) || hi > 8.0 * corner / f {
            return RadialFit {
                focal_px: f,
                abc: [0.0; 3],
                max_error_px: f64::INFINITY,
            };
        }
        hi += step;
    }
    let mut lo = hi - step;
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if ours(mid) < corner {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t_max = lo;
    const SAMPLES: usize = 64;
    let fit_at = |big_f: f64| -> ([f64; 3], f64) {
        // Pixel error e = F·t·(a(u³−1) + b(u²−1) + c(u−1) + 1) − ours(t).
        let mut ata = [[0.0f64; 3]; 3];
        let mut atb = [0.0f64; 3];
        let rows: Vec<([f64; 3], f64)> = (1..=SAMPLES)
            .map(|k| {
                let t = t_max * k as f64 / SAMPLES as f64;
                let u = big_f * t / s;
                let g = big_f * t;
                (
                    [g * (u.powi(3) - 1.0), g * (u * u - 1.0), g * (u - 1.0)],
                    ours(t) - g,
                )
            })
            .collect();
        for (a, b) in &rows {
            for i in 0..3 {
                atb[i] += a[i] * b;
                for j in 0..3 {
                    ata[i][j] += a[i] * a[j];
                }
            }
        }
        let abc = solve3(ata, atb).unwrap_or([0.0; 3]);
        let max = rows
            .iter()
            .map(|(a, b)| (a[0] * abc[0] + a[1] * abc[1] + a[2] * abc[2] - b).abs())
            .fold(0.0, f64::max);
        (abc, max)
    };
    let eval = |big_f: f64| {
        let (abc, max_error_px) = fit_at(big_f);
        RadialFit {
            focal_px: big_f,
            abc,
            max_error_px,
        }
    };
    let better = |a: RadialFit, b: RadialFit| {
        if b.max_error_px < a.max_error_px {
            b
        } else {
            a
        }
    };
    const STEPS: usize = 400;
    let coarse = (0..=STEPS)
        .map(|step| eval(f * (0.8 + 0.4 * step as f64 / STEPS as f64)))
        .reduce(better)
        .expect("non-empty scan");
    // Fine pass around the coarse optimum.
    let width = f * 0.4 / STEPS as f64;
    (0..=200)
        .map(|step| eval(coarse.focal_px - width + 2.0 * width * step as f64 / 200.0))
        .fold(coarse, better)
}

/// Solves a 3×3 system by Gaussian elimination with partial pivoting.
fn solve3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let pivot = (col..3).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[pivot][col].abs() < 1e-300 {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in col + 1..3 {
            let m = a[row][col] / a[col][col];
            let pivot_row = a[col];
            for (value, pivot_value) in a[row].iter_mut().zip(pivot_row).skip(col) {
                *value -= m * pivot_value;
            }
            b[row] -= m * b[col];
        }
    }
    let mut x = [0.0; 3];
    for row in (0..3).rev() {
        let sum: f64 = (row + 1..3).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - sum) / a[row][row];
    }
    Some(x)
}

/// Per-image PTGui white points, indexed like `project.images`: the
/// effective manual temperature (global Kelvin plus the image's offset,
/// clamped and averaged over white-balance groups exactly as the render
/// does) as `{"temperature": K}`, the form PTGui 12.27's editor saves in
/// `imagegroups[].images[].photometric.whitepoint`. An as-shot project
/// (`wb_kelvin == 0`) writes `null`, PTGui's own as-shot value: offsets
/// relative to the camera's white balance have no absolute temperature.
pub fn ptgui_whitepoints(project: &PanobellaProjectV1) -> Vec<Value> {
    use panobella_core::photometric::white_balance::WhiteBalanceParams;
    let global = project.photometric.wb_kelvin;
    if global == WhiteBalanceParams::AS_SHOT_KELVIN {
        return vec![Value::Null; project.images.len()];
    }
    let own: Vec<u32> = project
        .images
        .iter()
        .map(|img| {
            global.saturating_add_signed(img.wb_kelvin_offset).clamp(
                WhiteBalanceParams::KELVIN_MIN,
                WhiteBalanceParams::KELVIN_MAX,
            )
        })
        .collect();
    let mut groups: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for (img, k) in project.images.iter().zip(&own) {
        if let Some(gid) = img.wb_group_id.as_deref() {
            let e = groups.entry(gid).or_default();
            e.0 += u64::from(*k);
            e.1 += 1;
        }
    }
    project
        .images
        .iter()
        .zip(&own)
        .map(|(img, k)| {
            let kelvin = img
                .wb_group_id
                .as_deref()
                .and_then(|gid| groups.get(gid))
                .map_or(f64::from(*k), |(sum, n)| (*sum as f64 / *n as f64).round());
            json!({"temperature": kelvin})
        })
        .collect()
}

/// Builds the PTGui project JSON. `image_size` returns a source image's
/// pixel size as PTGui reads it; image paths are written relative to
/// `pts_dir` when they lie below it.
pub fn build_ptgui_project(
    project: &PanobellaProjectV1,
    project_dir: &Path,
    pts_dir: &Path,
    image_size: &mut dyn FnMut(&Path) -> anyhow::Result<(u32, u32)>,
    options: &PtGuiExportOptions,
) -> anyhow::Result<(PtGuiDocument, PtGuiExportReport)> {
    let solution = project
        .camera_solution
        .as_ref()
        .context("the project has no camera solution; align it first")?;
    let editor = &project.editor;
    let mut notes = Vec::new();
    if editor.view_offset_u != 0.0 || editor.view_offset_v != 0.0 {
        anyhow::bail!("view offsets have no PTGui equivalent; reset the view center first");
    }
    let global = {
        let g = panobella_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
            editor.global_yaw_deg,
            editor.global_pitch_deg,
            editor.global_roll_deg,
        );
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, v) in row.iter_mut().enumerate() {
                *v = g[(i, j)];
            }
        }
        m
    };

    // Images (enabled ones, project order) and their lenses: one PTGui lens
    // per distinct (focal, size).
    let mut groups = Vec::new();
    let mut lenses: Vec<Value> = Vec::new();
    let mut lens_keys: Vec<(u64, [u64; 3], u32, u32)> = Vec::new();
    let mut group_of_id: BTreeMap<u32, usize> = BTreeMap::new();
    let mut assets: Vec<crate::ptgui_mask::PtGuiAsset> = Vec::new();
    let mut masks_written = 0usize;
    let whitepoints = ptgui_whitepoints(project);
    for (img, whitepoint) in project
        .images
        .iter()
        .zip(whitepoints)
        .filter(|(i, _)| i.enabled)
    {
        let pose = solution
            .poses
            .get(&img.id)
            .with_context(|| format!("camera solution has no pose for image {}", img.id))?;
        anyhow::ensure!(
            pose.translation.is_none(),
            "image {}: camera translations (viewpoint/rig) have no PTGui write-back",
            img.id
        );
        let path = if img.image.path.is_absolute() {
            img.image.path.clone()
        } else {
            project_dir.join(&img.image.path)
        };
        let (w, h) =
            image_size(&path).with_context(|| format!("read the size of {}", path.display()))?;
        let PtGuiLens {
            projection,
            focal_px,
            crop_circle_px,
            abc,
        } = lens_projection(img.id, pose, w, h)?;
        let focal_mm = focal_px * FULL_FRAME_DIAGONAL_MM / f64::from(w).hypot(f64::from(h));
        let key = (
            focal_mm.to_bits() ^ projection.len() as u64,
            abc.map(f64::to_bits),
            w,
            h,
        );
        let lens_index = match lens_keys.iter().position(|k| *k == key) {
            Some(i) => i,
            None => {
                lens_keys.push(key);
                let mut lens = json!({
                    "lens": {
                        "params": {
                            "projection": projection,
                            "focallength": focal_mm,
                            "theoreticalfocallength": null,
                            "croprectanglesize": null,
                            "cropcenteroffset": {"longside": 0, "shortside": 0},
                            "a": abc[0], "b": abc[1], "c": abc[2],
                            "sensordiagonal": FULL_FRAME_DIAGONAL_MM,
                            "mirrored": false
                        },
                        "optimizerflags": {"fov": true, "a": true, "b": true, "c": true, "fisheyefactor": false}
                    },
                    "shift": {
                        "params": {"longside": 0, "shortside": 0},
                        "optimizerflags": {"longside": false, "shortside": false}
                    },
                    "shear": {
                        "params": {"hshear": 0, "vshear": 0},
                        "optimizerflags": {"hshear": false, "vshear": false}
                    },
                    "photometric": {"optimizevignetting": "yes", "vignettingcoefficients": [0, 0, 0, 0, 0]}
                });
                if let Some(radius) = crop_circle_px {
                    // PTGui fisheye lenses require the image-circle radius
                    // (source pixels; measured: 240 on a 640x480 180-degree
                    // circular fisheye covers the frame, 0.5 covers a dot).
                    lens["lens"]["params"]["cropcircleradius"] = json!(radius);
                }
                lenses.push(lens);
                lens_keys.len() - 1
            }
        };
        let (yaw, pitch, roll) = rotation_to_ptgui_ypr(&matmul(&global, &pose.rotation));
        let params = json!({
            "yaw": yaw, "pitch": pitch, "roll": roll,
            "vpx": 0, "vpy": 0, "vpd": 0, "vppan": 0, "vptilt": 0
        });
        let flags = json!({"yaw": false, "pitch": false, "roll": false, "vp": "reset"});
        // Source mask (red excludes, green prefers) as a PTGui mask asset.
        let maskbitmap = match project.masks.get(&img.id) {
            Some(mask) => {
                let mask_path = if mask.path.is_absolute() {
                    mask.path.clone()
                } else {
                    project_dir.join(&mask.path)
                };
                let rgb = panobella_core::input_guard::open_image(&mask_path)
                    .with_context(|| format!("read mask {}", mask_path.display()))?
                    .to_rgb8();
                let rgb = if rgb.dimensions() == (w, h) {
                    rgb
                } else {
                    image::imageops::resize(&rgb, w, h, image::imageops::FilterType::Nearest)
                };
                let classes: Vec<u8> = rgb
                    .pixels()
                    .map(|p| crate::ptgui_mask::classify_rgb(p[0], p[1]))
                    .collect();
                match crate::ptgui_mask::mask_png(w, h, &classes)? {
                    Some(png) => {
                        let asset = crate::ptgui_mask::PtGuiAsset::new("image/png", png);
                        let id = asset.id.clone();
                        if !assets.iter().any(|a| a.id == id) {
                            assets.push(asset);
                        }
                        masks_written += 1;
                        json!(id)
                    }
                    None => Value::Null,
                }
            }
            None => Value::Null,
        };
        group_of_id.insert(img.id, groups.len());
        groups.push(json!({
            "size": [w, h],
            "individuallens": null,
            "individualshift": null,
            "individualshear": null,
            "individualcropcenter": null,
            "globallens": lens_index,
            "viewrotate": "auto",
            "blendweight": 100.0,
            "position": {"params": params, "optimizerflags": flags},
            "maskbitmap": maskbitmap,
            "linkable": {"position": {"params": params, "optimizerflags": flags}, "maskbitmap": null},
            "images": [{
                "filename": relative_or_absolute(&path, pts_dir),
                "usecontrolpoints": true,
                "include": true,
                "includeinpreview": true,
                "useforphotometric": true,
                "photometric": {"flare": 0, "exposureoffset": 0, "whitepoint": whitepoint, "globalcameracurve": 0},
                "linkable": null
            }]
        }));
    }
    anyhow::ensure!(!groups.is_empty(), "the project has no enabled images");

    // Control points: V1 pairs between exported images, coordinates 1:1.
    let mut cps = Vec::new();
    match project.control_points.as_ref() {
        Some(ControlPoints::V1(v1)) => {
            for cp in v1.points.iter().filter(|c| c.enabled != Some(false)) {
                let ids = project.images.get(cp.image_i as usize).map(|i| i.id).zip(
                    project.images.get(cp.image_j as usize).map(|i| i.id),
                );
                let Some((gi, gj)) = ids.and_then(|(a, b)| {
                    group_of_id.get(&a).copied().zip(group_of_id.get(&b).copied())
                }) else {
                    continue;
                };
                // PTGui 12 stores whole-pixel coordinates; a fractional
                // value fails its loader ("Not a number: 379.5").
                let px = |v: f64| v.round() as i64;
                cps.push(json!({
                    "t": 0,
                    "0": [gi, 0, px(cp.point_i[0]), px(cp.point_i[1])],
                    "1": [gj, 0, px(cp.point_j[0]), px(cp.point_j[1])]
                }));
            }
        }
        Some(ControlPoints::V2(_)) => notes.push(
            "linked (v2) control points are not written; PTGui regenerates control points on demand"
                .to_string(),
        ),
        None => {}
    }

    let (pt_projection, hfov, vfov) = ptgui_projection(editor)?;
    let (w, h) = (
        f64::from(editor.output_width.max(1)),
        f64::from(editor.output_height.max(1)),
    );
    let crop = editor
        .crop_rect
        .as_ref()
        .map(|c| {
            [
                f64::from(c.x) / w,
                f64::from(c.y) / h,
                f64::from(c.x + c.width) / w,
                f64::from(c.y + c.height) / h,
            ]
        })
        .unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let (fileformat, datatype) = file_format(&project.output.format);
    let seamfinding = project.photometric.seam != "off";

    if masks_written > 0 {
        notes.push(format!(
            "{masks_written} source mask(s) written as PTGui mask bitmaps (PTGui 12.27 headless stitching has not been seen to apply them; check in the PTGui editor)"
        ));
    }
    notes.push(
        "exposure is left to PTGui's optimizer (hasbeenoptimized keeps the alignment)".to_string(),
    );
    if project.photometric.wb_kelvin != 0 {
        notes.push(
            "manual white balance written as PTGui per-image temperatures (PTGui 12.27 standard shows them but has not been seen to apply them)"
                .to_string(),
        );
    }
    if project.photometric.wb_tint != 0.0 || project.images.iter().any(|i| i.wb_tint_offset != 0.0)
    {
        notes.push("white-balance tint has no known PTGui field and is not written".to_string());
    }

    let mut doc = serde_json::Map::new();
    doc.insert(
        "$schema".into(),
        json!(pts_json::schema_url(PTGUI_WRITE_SCHEMA_VERSION)),
    );
    doc.insert("contenttype".into(), json!("com.ptgui.project"));
    doc.insert(
        "software".into(),
        json!(pts_json::authored_software_value()),
    );
    doc.insert("fileversion".into(), json!(PTGUI_WRITE_SCHEMA_VERSION));
    doc.insert("compatibleversion".into(), json!(6));
    doc.insert("compatibleapplication".into(), json!("PTGui 11"));
    doc.insert(
        "project".into(),
        json!({
            "pathseparator": "/",
            "metadata": {
                "resolution": project.metadata.resolution_ppi.map_or(300.0, f64::from),
                "overridelatitude": null,
                "overridelongitude": null,
                "overridedirection": null
            },
            "outputcomponents": {
                "hdrlayers": false, "hdrblendplanes": false, "hdrblended": false,
                "ldrpanorama": true, "ldrlayers": false, "ldrblendplanes": false
            },
            "outputsize": {"mode": "relative", "fractionofoptimumsize": 1},
            "blend": {
                "seamfinding": seamfinding,
                "seamfindingprecision": -3,
                "engine": "zerooverlap",
                "redmasktransparent": true,
                "fillholes": false,
                "maskpushseams": true
            },
            "hasbeenoptimized": true,
            "autocpdone": true,
            "simpleproject": false,
            "templateapplied": false,
            "panoramaparams": {
                "outputfile": options.output_file.clone().unwrap_or_default(),
                "hfov": hfov,
                "vfov": vfov,
                "projection": pt_projection,
                "interpolator": "default",
                "fileformat": fileformat,
                "jpegparams": {"quality": 95},
                "tiffparams": {"compression": "lzw", "datatype": datatype, "alphatype": "associated"},
                "psdparams": {"compression": "packbits", "datatype": datatype, "layermode": "layered"},
                "outputcrop": crop,
                "useiccprofilefromsourceimages": true
            },
            "optimizer": {
                "hvcpmode": "twopass",
                "linkpitch": false,
                "linkroll": false,
                "simplemode": true,
                "simplemodesettings": {
                    "optimizefov": true,
                    "optimizelens": "heavyplusshift",
                    "anchorimagegroup": 0,
                    "anchorimage": null
                }
            },
            "globallenses": lenses,
            "photometric": {
                "whitepoint": null,
                "exposureoffset": 0,
                "exposurecompensation": false,
                "optimizeexposure": "auto",
                "optimizewhitebalance": "no",
                "optimizeflare": "no"
            },
            "imagegroups": groups,
            "controlpoints": cps
        }),
    );
    let report = PtGuiExportReport {
        images: project.images.iter().filter(|i| i.enabled).count(),
        lenses: lens_keys.len(),
        control_points: cps_len(&doc),
        projection: pt_projection.to_string(),
        hfov_deg: hfov,
        vfov_deg: vfov,
        notes,
    };
    Ok((
        PtGuiDocument {
            json: Value::Object(doc),
            assets,
        },
        report,
    ))
}

fn cps_len(doc: &serde_json::Map<String, Value>) -> usize {
    doc.get("project")
        .and_then(|p| p.get("controlpoints"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

/// Writes [`build_ptgui_project`] to `out` (pretty JSON, like PTGui).
pub fn write_ptgui_project(
    project: &PanobellaProjectV1,
    project_dir: &Path,
    out: &Path,
    image_size: &mut dyn FnMut(&Path) -> anyhow::Result<(u32, u32)>,
    options: &PtGuiExportOptions,
) -> anyhow::Result<PtGuiExportReport> {
    let pts_dir = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let (doc, report) = build_ptgui_project(project, project_dir, pts_dir, image_size, options)?;
    // Schema self-check through our own reader before anything is written.
    let text = doc.to_text()?;
    pts_json::PtsDocument::from_str(&text).map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::project_fs::write_file_atomic(out, text.as_bytes(), false)
        .with_context(|| format!("write {}", out.display()))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptgui_pose_bridge::{
        convert_ptgui_geometry, ptgui_ypr_to_rotation, read_ptgui_project_facts,
    };

    #[test]
    fn ypr_inverse_round_trips() {
        for &(y, p, r) in &[
            (0.0, 0.0, 0.0),
            (-44.7, 1.43, -1.46),
            (170.0, -60.0, 25.0),
            (-120.5, 80.0, -170.0),
            (33.0, -12.0, 179.0),
            // Zenith and nadir shots.
            (40.0, 90.0, 10.0),
            (-75.0, -90.0, -30.0),
        ] {
            let m = ptgui_ypr_to_rotation(y, p, r);
            let (y2, p2, r2) = rotation_to_ptgui_ypr(&m);
            let back = ptgui_ypr_to_rotation(y2, p2, r2);
            for i in 0..3 {
                for j in 0..3 {
                    assert!((back[i][j] - m[i][j]).abs() < 1e-12, "{y},{p},{r}");
                }
            }
        }
    }

    fn project_json(global_yaw: f64) -> PanobellaProjectV1 {
        let poses: serde_json::Map<String, Value> = (0..3)
            .map(|i| {
                let yaw = -30.0 + 30.0 * f64::from(i);
                (
                    i.to_string(),
                    json!({
                        "rotation": ptgui_ypr_to_rotation(yaw, 2.0, -1.0),
                        "focal_length_px": 900.0
                    }),
                )
            })
            .collect();
        let images: Vec<Value> = (0..3)
            .map(|i| json!({"id": i, "image": {"path": format!("img/{i}.jpg")}}))
            .collect();
        let editor = panobella_core::panorama::EditorState {
            projection: Projection::Cylindrical,
            output_width: 2000,
            output_height: 500,
            global_yaw_deg: global_yaw,
            crop_rect: Some(panobella_core::panorama::CropRect {
                x: 100,
                y: 50,
                width: 1600,
                height: 400,
            }),
            ..Default::default()
        };
        let json = json!({
            "version": 1,
            "images": images,
            "editor": serde_json::to_value(editor).unwrap(),
            "camera_solution": {
                "version": 2, "poses": poses, "inputs_hash": "x",
                "mean_reprojection_error_px": 1.0, "solver": "test"
            },
            "control_points": {"version": 1, "points": [
                {"image_i": 0, "image_j": 1, "point_i": [600.0, 300.0], "point_j": [80.5, 310.0]},
                {"image_i": 1, "image_j": 2, "point_i": [610.0, 200.0], "point_j": [90.0, 205.0], "enabled": false}
            ]}
        });
        PanobellaProjectV1::parse_bytes(json.to_string().as_bytes()).unwrap()
    }

    #[test]
    fn written_project_reads_back_with_the_same_geometry() {
        let project = project_json(15.0);
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("p.pts");
        let report = write_ptgui_project(
            &project,
            dir.path(),
            &out,
            &mut |_| Ok((1200, 800)),
            &PtGuiExportOptions {
                output_file: Some("pano.tif".into()),
            },
        )
        .unwrap();
        assert_eq!(
            (report.images, report.lenses, report.control_points),
            (3, 1, 1)
        );
        assert_eq!(report.projection, "cylindrical");

        let text = std::fs::read_to_string(&out).unwrap();
        let doc = pts_json::PtsDocument::from_str(&text).unwrap();
        assert_eq!(doc.schema_version(), 33);
        let facts = read_ptgui_project_facts(&doc).unwrap();
        assert_eq!(facts.images[1].filename.as_deref(), Some("img/1.jpg"));
        assert_eq!(facts.panorama.outputcrop, [0.05, 0.1, 0.85, 0.9]);
        let conv = convert_ptgui_geometry(&facts).unwrap();
        assert!((conv.focal_length_px - 900.0).abs() < 1e-9);
        let g = panobella_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(15.0, 0.0, 0.0);
        for (i, pose) in conv.poses.iter().enumerate() {
            let ours = project.camera_solution.as_ref().unwrap().poses[&(i as u32)].rotation;
            for (r, row) in pose.rotation.iter().enumerate() {
                for (c, got) in row.iter().enumerate() {
                    let want: f64 = (0..3).map(|k| g[(r, k)] * ours[k][c]).sum();
                    assert!((got - want).abs() < 1e-12, "image {i}");
                }
            }
        }
        assert_eq!(facts.control_points.len(), 1);
        // Whole pixels: PTGui 12 refuses fractional control-point coordinates.
        assert_eq!(facts.control_points[0].point_j, [81.0, 310.0]);
        assert!(text.contains("81"));
        assert!(!text.contains("80.5"));
    }

    #[test]
    fn manual_white_balance_becomes_ptgui_temperatures() {
        let mut project = project_json(0.0);
        let dir = tempfile::tempdir().unwrap();
        let build = |project: &PanobellaProjectV1| {
            build_ptgui_project(
                project,
                dir.path(),
                dir.path(),
                &mut |_| Ok((1200, 800)),
                &PtGuiExportOptions::default(),
            )
            .unwrap()
            .0
            .json
        };
        let whitepoint = |doc: &Value, g: usize| {
            doc["project"]["imagegroups"][g]["images"][0]["photometric"]["whitepoint"].clone()
        };
        // As shot (new-capture default): PTGui's own null.
        project.photometric.wb_kelvin = 0;
        project.images[1].wb_kelvin_offset = 700;
        let doc = build(&project);
        assert!((0..3).all(|g| whitepoint(&doc, g).is_null()));
        // Manual: global + offset, clamped, group-averaged — the PTGui
        // 12.27 editor's `{"temperature": K}` form.
        project.photometric.wb_kelvin = 5000;
        project.images[0].wb_kelvin_offset = -40_000;
        project.images[1].wb_group_id = Some("g".into());
        project.images[2].wb_group_id = Some("g".into());
        let doc = build(&project);
        assert_eq!(whitepoint(&doc, 0), json!({"temperature": 1000.0}));
        assert_eq!(whitepoint(&doc, 1), json!({"temperature": 5350.0}));
        assert_eq!(whitepoint(&doc, 2), json!({"temperature": 5350.0}));
        // Disabled images are skipped without shifting the others.
        project.images[0].enabled = false;
        let doc = build(&project);
        assert_eq!(whitepoint(&doc, 0), json!({"temperature": 5350.0}));
    }

    #[test]
    fn masks_become_ptgui_mask_assets() {
        let mut project = project_json(0.0);
        let dir = tempfile::tempdir().unwrap();
        let mut mask = image::RgbImage::new(1200, 800);
        for y in 100..200 {
            for x in 50..300 {
                mask.put_pixel(x, y, image::Rgb([255, 0, 0]));
            }
        }
        mask.save(dir.path().join("m1.png")).unwrap();
        project.masks.insert(
            1,
            crate::MaskRefV1 {
                path: "m1.png".into(),
                content_hash: None,
                width: None,
                height: None,
            },
        );
        let out = dir.path().join("p.pts");
        let report = write_ptgui_project(
            &project,
            dir.path(),
            &out,
            &mut |_| Ok((1200, 800)),
            &Default::default(),
        )
        .unwrap();
        assert!(report.notes.iter().any(|n| n.contains("1 source mask")));
        let text = std::fs::read_to_string(&out).unwrap();
        // Assets come last, keys in PTGui's order.
        let assets_at = text.find("\"assets\"").unwrap();
        assert!(assets_at > text.find("\"project\"").unwrap());
        let entry = &text[assets_at..];
        let pos = |k: &str| entry.find(&format!("\"{k}\"")).unwrap();
        assert!(pos("id") < pos("contenttype") && pos("contenttype") < pos("size"));
        assert!(pos("size") < pos("encodedsize") && pos("encodedsize") < pos("data"));
        let v: Value = serde_json::from_str(&text).unwrap();
        let groups = v["project"]["imagegroups"].as_array().unwrap();
        assert!(groups[0]["maskbitmap"].is_null() && groups[2]["maskbitmap"].is_null());
        let id = groups[1]["maskbitmap"].as_str().unwrap();
        let asset = &v["assets"][0];
        assert_eq!(asset["id"], json!(id));
        assert_eq!(asset["contenttype"], json!("image/png"));
        // The PNG decodes to the red block at the mask's position.
        let data = asset["data"].as_str().unwrap();
        assert_eq!(asset["encodedsize"].as_u64().unwrap() as usize, data.len());
        let png = decode_base64(data);
        assert_eq!(asset["size"].as_u64().unwrap() as usize, png.len());
        assert_eq!(crate::ptgui_mask::md5_hex(&png), id);
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (1200, 800));
        assert_eq!(img.get_pixel(60, 150).0, [255, 0, 0]);
        assert_eq!(img.get_pixel(600, 500).0, [0, 0, 0]);
        pts_json::PtsDocument::from_str(&text).unwrap();
    }

    fn decode_base64(s: &str) -> Vec<u8> {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut acc = 0u32;
        let mut bits = 0;
        for c in s.bytes().filter(|&c| c != b'=') {
            acc = (acc << 6) | T.iter().position(|&t| t == c).unwrap() as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        out
    }

    #[test]
    fn fisheye_lenses_export_with_their_image_circle() {
        let mut project = project_json(0.0);
        let solution = project.camera_solution.as_mut().unwrap();
        let mut fisheye = panobella_core::lens::LensParams::from_image_size_default(1200, 800);
        fisheye.kind = panobella_core::lens::LensModelKind::FisheyeEquidistant;
        fisheye.fx = 500.0;
        fisheye.fy = 500.0;
        for pose in solution.poses.values_mut() {
            pose.focal_length_px = 500.0;
            pose.lens = Some(fisheye);
        }
        let dir = tempfile::tempdir().unwrap();
        let (doc, _) = build_ptgui_project(
            &project,
            dir.path(),
            dir.path(),
            &mut |_| Ok((1200, 800)),
            &Default::default(),
        )
        .unwrap();
        let params = &doc.json["project"]["globallenses"][0]["lens"]["params"];
        assert_eq!(params["projection"], json!("circularfisheye"));
        let focal_mm = params["focallength"].as_f64().unwrap();
        assert!((focal_mm - 500.0 * FULL_FRAME_DIAGONAL_MM / 1200f64.hypot(800.0)).abs() < 1e-9);
        let radius = params["cropcircleradius"].as_f64().unwrap();
        assert!((radius - 500.0 * std::f64::consts::FRAC_PI_2).abs() < 1e-9);
        // Distortion terms stay refused.
        let mut distorted = project.clone();
        for pose in distorted
            .camera_solution
            .as_mut()
            .unwrap()
            .poses
            .values_mut()
        {
            pose.lens.as_mut().unwrap().k1 = 0.05;
        }
        let err = build_ptgui_project(
            &distorted,
            dir.path(),
            dir.path(),
            &mut |_| Ok((1200, 800)),
            &Default::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("distortion"), "{err}");
    }

    /// PTGui's forward radial map, as `align_bench.py` evaluates it.
    fn ptgui_radius(big_f: f64, abc: [f64; 3], s: f64, t: f64) -> f64 {
        let u = big_f * t / s;
        let [a, b, c] = abc;
        big_f * t * (a * u.powi(3) + b * u * u + c * u + (1.0 - a - b - c))
    }

    #[test]
    fn radial_k1_k2_convert_to_ptgui_abc() {
        // A phone main camera and a tele (the scorecard's refined values).
        for (f, k1, k2, w, h) in [
            (2740.0, -0.002, 0.024, 4080u32, 3060u32),
            (2700.0, 0.13, -0.20, 4064, 3044),
            (6900.0, -0.331, 3.884, 3648, 2736),
        ] {
            let fit = ptgui_radial_from_radtan(f, k1, k2, w, h);
            assert!(fit.max_error_px < MAX_RADIAL_FIT_ERROR_PX, "{fit:?}");
            let s = f64::from(w.min(h)) * 0.5;
            let corner = f64::from(w).hypot(f64::from(h)) * 0.5;
            for k in 1..=50 {
                let r = corner * f64::from(k) / 50.0;
                // Invert our map at radius r (fixed point), then compare.
                let mut t = r / f;
                for _ in 0..50 {
                    t = r / (f * (1.0 + k1 * t * t + k2 * t.powi(4)));
                }
                let theirs = ptgui_radius(fit.focal_px, fit.abc, s, t);
                assert!(
                    (theirs - r).abs() <= fit.max_error_px + 0.05,
                    "f {f} r {r}: {theirs} vs fit {fit:?}"
                );
            }
        }
    }

    #[test]
    fn pinhole_radial_lenses_export_their_abc() {
        let mut project = project_json(0.0);
        for pose in project.camera_solution.as_mut().unwrap().poses.values_mut() {
            let mut lens = panobella_core::lens::LensParams::from_image_size_default(1200, 800);
            lens.fx = 1000.0;
            lens.fy = 1000.0;
            lens.cx = 599.5;
            lens.cy = 399.5;
            lens.k1 = -0.05;
            lens.k2 = 0.02;
            pose.focal_length_px = 1000.0;
            pose.lens = Some(lens);
        }
        let dir = tempfile::tempdir().unwrap();
        let (doc, _) = build_ptgui_project(
            &project,
            dir.path(),
            dir.path(),
            &mut |_| Ok((1200, 800)),
            &Default::default(),
        )
        .unwrap();
        let lenses = doc.json["project"]["globallenses"].as_array().unwrap();
        assert_eq!(lenses.len(), 1, "one shared lens");
        let params = &lenses[0]["lens"]["params"];
        assert_eq!(params["projection"], json!("rectilinear"));
        let fit = ptgui_radial_from_radtan(1000.0, -0.05, 0.02, 1200, 800);
        for (key, v) in ["a", "b", "c"].iter().zip(fit.abc) {
            assert!((params[*key].as_f64().unwrap() - v).abs() < 1e-12);
        }
        assert!(fit.abc.iter().any(|v| v.abs() > 1e-3), "{fit:?}");
        let focal_mm = params["focallength"].as_f64().unwrap();
        assert!(
            (focal_mm - fit.focal_px * FULL_FRAME_DIAGONAL_MM / 1200f64.hypot(800.0)).abs() < 1e-9
        );
        // Tangential terms stay refused.
        for pose in project.camera_solution.as_mut().unwrap().poses.values_mut() {
            pose.lens.as_mut().unwrap().p1 = 0.001;
        }
        let err = build_ptgui_project(
            &project,
            dir.path(),
            dir.path(),
            &mut |_| Ok((1200, 800)),
            &Default::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("tangential"), "{err}");
    }

    #[test]
    fn unaligned_or_distorted_projects_are_refused() {
        let mut project = project_json(0.0);
        let dir = tempfile::tempdir().unwrap();
        let mut size = |_: &Path| Ok((1200, 800));
        let mut p = project.clone();
        p.camera_solution = None;
        let err = build_ptgui_project(&p, dir.path(), dir.path(), &mut size, &Default::default())
            .unwrap_err();
        assert!(err.to_string().contains("align"), "{err}");
        project.editor.view_offset_u = 0.1;
        let err = build_ptgui_project(
            &project,
            dir.path(),
            dir.path(),
            &mut size,
            &Default::default(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("view offsets"), "{err}");
    }
}
