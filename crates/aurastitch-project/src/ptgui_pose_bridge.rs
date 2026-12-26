//! Pose bridge: inject a PTGui project's solved geometry into an AuraStitch
//! project (`.pts` → `camera_solution` + editor framing).
//!
//! PTGui-written project files (`.pts`, schema-pinned JSON with
//! `contenttype = "com.ptgui.project"`) carry the solved alignment as
//! per-image `yaw`/`pitch`/`roll` (degrees), per-lens millimeter facts
//! (`focallength`, `sensordiagonal`, `a`/`b`/`c` distortion), and the output
//! geometry (`panoramaparams.projection/hfov/vfov`). This module converts
//! those facts into the pieces our render path consumes directly:
//!
//! - **Poses**: one [`aurastitch_core::types::CameraPose`] per image. Injected
//!   through `project.camera_solution` (with a matching inputs hash) the
//!   render/export path reuses them verbatim and skips bundle adjustment
//!   (see `pipeline::project_camera_solution_result`).
//! - **Control points**: PTGui's control points become our V1 control points
//!   so the inputs hash covers the same geometry the poses were solved from.
//! - **Output geometry**: the `.pts` panorama projection/FOV/raster size
//!   becomes the editor framing (projection, full-projection canvas,
//!   `crop_rect`), authored project state per ADR-0004 — never a render-path
//!   change.
//!
//! # Convention mapping (empirically derived)
//!
//! PTGui's stored per-image angles map onto our y-up solver world (ADR-0011) as
//! `R_world_from_cam = Ry(yaw)·Rx(−pitch)·Rz(−roll)`: roll about the optical
//! axis, then pitch, then yaw about the world vertical, with pitch and roll
//! sign-flipped by the y-mirror between the two conventions. It is
//! [`rotation_matrix_from_yaw_pitch_roll_deg`] with those two signs, so yaw is
//! the azimuth and pitch the elevation of the optical axis. Fitted against
//! PTGui's own control points over all 6 composition orders and 8 sign choices:
//! on pitched sets this one is the only fit (the pitched fixture in
//! `aurastitch-tests`; 15 real sets agree); the reverse order only fits nearly
//! unpitched sets. The gauge aligns naturally: PTGui yaw 0 / pitch 0 (panorama
//! center / horizon) is our canvas center (`u = 0.5`, `v = 0.5`) for the
//! cylindrical output, so no global offset is applied.
//!
//! [`rotation_matrix_from_yaw_pitch_roll_deg`]: aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg
//!
//! # What is deliberately NOT converted
//!
//! - **Lens distortion `a`/`b`/`c`**: a different radial-polynomial family with
//!   a different gauge than our radtan terms — never copied. Nonzero
//!   coefficients are recorded in the report as a residual term. (The fixture's
//!   coefficients move the image by ≤0.06 % of the radius — sub-pixel; the
//!   calibration writeup carries the residual.)
//! - **Lens shift / shear / crop**: not modeled; recorded as notes when
//!   nonzero.
//! - **Photometric facts** (vignetting coefficients, exposure/WB settings):
//!   our photometric pipeline runs its own solve; the bridge is geometry
//!   only.
//!
//! # Opt-in tooling
//!
//! Nothing here touches a default render path: the bridge only writes
//! authored project state (poses, control points, editor framing) when a
//! caller asks for it. Defaults stay byte-identical.

use anyhow::Context as _;
use serde::Deserialize;

use aurastitch_core::control_points::{ControlPoint, ControlPoints, ControlPointsV1};
use aurastitch_core::euler::RotationMatrix3;
use aurastitch_core::interop::pts_json::PtsDocument;
use aurastitch_core::types::CameraPose;

use crate::AuraProjectV1;

/// Solver provenance label stamped on bridged camera solutions.
pub const PTGUI_POSE_BRIDGE_SOLVER: &str = "import-ptgui-poses";

/// Panorama projection strings verified against a real PTGui 12.27-written
/// project file. Anything else is rejected rather than guessed — the
/// same discipline as the lens-database importer's projection vocabulary.
pub const PTGUI_PANO_PROJECTION_VERIFIED: &[&str] = &["cylindrical"];

/// Lens projection strings verified against real PTGui-written files
/// (`rectilinear`: lens DB + project files).
pub const PTGUI_LENS_PROJECTION_VERIFIED: &[&str] = &["rectilinear"];

/// A parsed PTGui project: the facts the bridge consumes, in `.pts` order.
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiProjectFacts {
    /// Per-image geometry facts, in the `.pts` `imagegroups` order. PTGui
    /// control points reference images by index into this vector.
    pub images: Vec<PtGuiImageFacts>,
    /// Per-lens optical facts, in the `.pts` `globallenses` order.
    pub lenses: Vec<PtGuiLensFacts>,
    /// Output panorama geometry.
    pub panorama: PtGuiPanoramaFacts,
    /// Control points, in `.pts` order (`t = 0` normal control points only;
    /// anything else is skipped and counted in
    /// [`PoseBridgeConversion::skipped_control_points`]).
    pub control_points: Vec<PtGuiControlPoint>,
    /// Skipped control point count with the reason summary.
    pub skipped_control_points: usize,
}

/// Per-image facts (one PTGui `imagegroups` entry; one image per group —
/// multi-image groups are rejected).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiImageFacts {
    pub yaw_deg: f64,
    pub pitch_deg: f64,
    pub roll_deg: f64,
    pub width: u32,
    pub height: u32,
    /// Source filename as stored (relative paths in sanitized files).
    pub filename: Option<String>,
    /// Index into [`PtGuiProjectFacts::lenses`].
    pub lens_index: u32,
}

/// Per-lens optical facts (PTGui `globallenses` entry).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiLensFacts {
    pub projection: String,
    pub focal_length_mm: f64,
    pub sensor_diagonal_mm: f64,
    /// PTGui radial distortion coefficients. Recorded, never converted
    /// (different polynomial family and gauge).
    pub distortion_abc: [f64; 3],
    /// Lens shift (decentering), recorded when nonzero, never converted.
    pub shift_longside: f64,
    pub shift_shortside: f64,
}

/// Output panorama geometry (PTGui `panoramaparams`).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiPanoramaFacts {
    pub projection: String,
    pub hfov_deg: f64,
    pub vfov_deg: f64,
    /// Relative output crop (`outputcrop`, `[0, 0, 1, 1]` on the fixture).
    /// Anything else is recorded as a note and ignored (the bridge crops to
    /// the PTGui raster dimensions instead).
    pub outputcrop: [f64; 4],
}

/// One PTGui control point (image indices are [`PtGuiProjectFacts::images`]
/// indices; pixel coordinates are top-left-origin, y-down).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiControlPoint {
    pub image_i: u32,
    pub point_i: [f64; 2],
    pub image_j: u32,
    pub point_j: [f64; 2],
}

// ---------------------------------------------------------------------------
// .pts payload deserialization (field shapes verified against a real PTGui
// 12.27-written fileversion-33 project)
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct PtGuiProjectPayload {
    #[serde(default)]
    imagegroups: Vec<PtGuiImageGroupRaw>,
    #[serde(default)]
    globallenses: Vec<PtGuiLensGroupRaw>,
    #[serde(default)]
    panoramaparams: Option<PtGuiPanoramaParamsRaw>,
    #[serde(default)]
    controlpoints: Vec<PtGuiControlPointRaw>,
}

#[derive(Debug, Deserialize)]
struct PtGuiImageGroupRaw {
    #[serde(default)]
    size: Option<[u32; 2]>,
    #[serde(default)]
    position: Option<PtGuiPositionRaw>,
    #[serde(default)]
    images: Vec<PtGuiImageEntryRaw>,
    #[serde(default)]
    globallens: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct PtGuiPositionRaw {
    #[serde(default)]
    params: Option<PtGuiPositionParamsRaw>,
}

#[derive(Debug, Deserialize)]
struct PtGuiPositionParamsRaw {
    #[serde(default)]
    yaw: Option<f64>,
    #[serde(default)]
    pitch: Option<f64>,
    #[serde(default)]
    roll: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct PtGuiImageEntryRaw {
    #[serde(default)]
    filename: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PtGuiLensGroupRaw {
    #[serde(default)]
    lens: Option<PtGuiLensWrapperRaw>,
    #[serde(default)]
    shift: Option<PtGuiShiftRaw>,
}

/// PTGui nests the optical fields under `lens.params`.
#[derive(Debug, Deserialize)]
struct PtGuiLensWrapperRaw {
    #[serde(default)]
    params: Option<PtGuiLensParamsRaw>,
}

#[derive(Debug, Deserialize)]
struct PtGuiLensParamsRaw {
    #[serde(default)]
    projection: Option<String>,
    #[serde(default)]
    focallength: Option<f64>,
    #[serde(default)]
    sensordiagonal: Option<f64>,
    #[serde(default)]
    a: Option<f64>,
    #[serde(default)]
    b: Option<f64>,
    #[serde(default)]
    c: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct PtGuiShiftRaw {
    #[serde(default)]
    params: Option<PtGuiShiftParamsRaw>,
}

#[derive(Debug, Deserialize)]
struct PtGuiShiftParamsRaw {
    #[serde(default)]
    longside: Option<f64>,
    #[serde(default)]
    shortside: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct PtGuiPanoramaParamsRaw {
    #[serde(default)]
    projection: Option<String>,
    #[serde(default)]
    hfov: Option<f64>,
    #[serde(default)]
    vfov: Option<f64>,
    #[serde(default)]
    outputcrop: Option<Vec<f64>>,
}

/// PTGui control point: `{"t": <type>, "0": [image, lens, x, y],
/// "1": [image, lens, x, y]}` (endpoint shape verified on a real v33 file;
/// the second endpoint element is the image's lens index, always 0 on
/// single-lens projects).
#[derive(Debug, Deserialize)]
struct PtGuiControlPointRaw {
    #[serde(default)]
    t: Option<i64>,
    #[serde(rename = "0", default)]
    first: Option<Vec<serde_json::Value>>,
    #[serde(rename = "1", default)]
    second: Option<Vec<serde_json::Value>>,
}

fn endpoint_to_parts(raw: &[serde_json::Value], label: &str) -> anyhow::Result<(u32, [f64; 2])> {
    anyhow::ensure!(
        raw.len() >= 4,
        "control point endpoint '{label}' needs [image, lens, x, y], got {raw:?}"
    );
    let image = raw[0]
        .as_u64()
        .with_context(|| format!("control point endpoint '{label}' image index"))?;
    let x = raw[2]
        .as_f64()
        .with_context(|| format!("control point endpoint '{label}' x"))?;
    let y = raw[3]
        .as_f64()
        .with_context(|| format!("control point endpoint '{label}' y"))?;
    Ok((u32::try_from(image)?, [x, y]))
}

/// Parse the PTGui project facts from a schema-validated [`PtsDocument`].
pub fn read_ptgui_project_facts(doc: &PtsDocument) -> anyhow::Result<PtGuiProjectFacts> {
    let project = doc
        .extra()
        .get("project")
        .ok_or_else(|| anyhow::anyhow!(".pts has no 'project' object"))?;
    let payload: PtGuiProjectPayload = serde_json::from_value(project.clone())
        .context("decode PTGui project payload (imagegroups/globallenses/panoramaparams)")?;

    anyhow::ensure!(
        !payload.imagegroups.is_empty(),
        ".pts has no imagegroups (nothing to bridge)"
    );

    let lenses: Vec<PtGuiLensFacts> = payload
        .globallenses
        .iter()
        .map(|l| {
            let lens = l
                .lens
                .as_ref()
                .and_then(|w| w.params.as_ref())
                .ok_or_else(|| anyhow::anyhow!("globallenses entry has no lens.params object"))?;
            Ok(PtGuiLensFacts {
                projection: lens
                    .projection
                    .clone()
                    .ok_or_else(|| anyhow::anyhow!("globallenses lens has no projection"))?,
                focal_length_mm: lens
                    .focallength
                    .ok_or_else(|| anyhow::anyhow!("globallenses lens has no focallength"))?,
                sensor_diagonal_mm: lens
                    .sensordiagonal
                    .ok_or_else(|| anyhow::anyhow!("globallenses lens has no sensordiagonal"))?,
                distortion_abc: [
                    lens.a.unwrap_or(0.0),
                    lens.b.unwrap_or(0.0),
                    lens.c.unwrap_or(0.0),
                ],
                shift_longside: l
                    .shift
                    .as_ref()
                    .and_then(|s| s.params.as_ref())
                    .and_then(|p| p.longside)
                    .unwrap_or(0.0),
                shift_shortside: l
                    .shift
                    .as_ref()
                    .and_then(|s| s.params.as_ref())
                    .and_then(|p| p.shortside)
                    .unwrap_or(0.0),
            })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(
        !lenses.is_empty(),
        ".pts has no globallenses (cannot derive pixel intrinsics)"
    );

    let mut images = Vec::with_capacity(payload.imagegroups.len());
    for (idx, group) in payload.imagegroups.iter().enumerate() {
        let size = group
            .size
            .ok_or_else(|| anyhow::anyhow!("imagegroups[{idx}] has no size"))?;
        anyhow::ensure!(
            size[0] > 0 && size[1] > 0,
            "imagegroups[{idx}] has a degenerate size {size:?}"
        );
        let params = group
            .position
            .as_ref()
            .and_then(|p| p.params.as_ref())
            .ok_or_else(|| anyhow::anyhow!("imagegroups[{idx}] has no position.params"))?;
        anyhow::ensure!(
            group.images.len() <= 1,
            "imagegroups[{idx}] carries {} images; the bridge supports one image per group",
            group.images.len()
        );
        images.push(PtGuiImageFacts {
            yaw_deg: params.yaw.unwrap_or(0.0),
            pitch_deg: params.pitch.unwrap_or(0.0),
            roll_deg: params.roll.unwrap_or(0.0),
            width: size[0],
            height: size[1],
            filename: group.images.first().and_then(|i| i.filename.clone()),
            lens_index: group.globallens.unwrap_or(0),
        });
    }

    let pano = payload
        .panoramaparams
        .ok_or_else(|| anyhow::anyhow!(".pts has no panoramaparams (no output geometry)"))?;
    let projection = pano
        .projection
        .ok_or_else(|| anyhow::anyhow!("panoramaparams has no projection"))?;
    anyhow::ensure!(
        PTGUI_PANO_PROJECTION_VERIFIED.contains(&projection.as_str()),
        "unsupported PTGui panorama projection '{projection}' (verified: {:?}); \
         extend PTGUI_PANO_PROJECTION_VERIFIED only against a real file",
        PTGUI_PANO_PROJECTION_VERIFIED
    );
    for lens in &lenses {
        anyhow::ensure!(
            PTGUI_LENS_PROJECTION_VERIFIED.contains(&lens.projection.as_str()),
            "unsupported PTGui lens projection '{}' (verified: {:?})",
            lens.projection,
            PTGUI_LENS_PROJECTION_VERIFIED
        );
    }
    let mut outputcrop = [0.0f64; 4];
    if let Some(crop) = pano.outputcrop.as_ref() {
        if crop.len() == 4 {
            outputcrop.copy_from_slice(crop);
        }
    }
    let panorama = PtGuiPanoramaFacts {
        projection,
        hfov_deg: pano.hfov.unwrap_or(0.0),
        vfov_deg: pano.vfov.unwrap_or(0.0),
        outputcrop,
    };

    let mut control_points = Vec::new();
    let mut skipped = 0usize;
    for raw in &payload.controlpoints {
        let cp_type = raw.t.unwrap_or(0);
        let (Some(first), Some(second)) = (&raw.first, &raw.second) else {
            skipped += 1;
            continue;
        };
        if cp_type != 0 {
            // Only the normal control-point type is file-verified; anything
            // else (line CPs etc.) is skipped rather than guessed.
            skipped += 1;
            continue;
        }
        let (image_i, point_i) = endpoint_to_parts(first, "0")?;
        let (image_j, point_j) = endpoint_to_parts(second, "1")?;
        let n = images.len() as u32;
        if image_i >= n || image_j >= n {
            skipped += 1;
            continue;
        }
        control_points.push(PtGuiControlPoint {
            image_i,
            point_i,
            image_j,
            point_j,
        });
    }

    Ok(PtGuiProjectFacts {
        images,
        lenses,
        panorama,
        control_points,
        skipped_control_points: skipped,
    })
}

// ---------------------------------------------------------------------------
// Geometry conversion
// ---------------------------------------------------------------------------

/// Rotation about the world axis `y` (right-handed, radians).
fn rot_y(angle: f64) -> RotationMatrix3 {
    let (s, c) = angle.sin_cos();
    [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]]
}

/// Rotation about the world axis `x` (right-handed, radians).
fn rot_x(angle: f64) -> RotationMatrix3 {
    let (s, c) = angle.sin_cos();
    [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]]
}

/// Rotation about the world axis `z` (right-handed, radians).
fn rot_z(angle: f64) -> RotationMatrix3 {
    let (s, c) = angle.sin_cos();
    [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]
}

fn matmul(a: &RotationMatrix3, b: &RotationMatrix3) -> RotationMatrix3 {
    let mut out = [[0.0f64; 3]; 3];
    for (i, row) in out.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

fn matvec(m: &RotationMatrix3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// PTGui stored `(yaw, pitch, roll)` in degrees → our y-up world-from-camera
/// rotation: `R = Ry(yaw)·Rx(−pitch)·Rz(−roll)` (see the module docs).
pub fn ptgui_ypr_to_rotation(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> RotationMatrix3 {
    let d2r = std::f64::consts::PI / 180.0;
    matmul(
        &rot_y(yaw_deg * d2r),
        &matmul(&rot_x(-pitch_deg * d2r), &rot_z(-roll_deg * d2r)),
    )
}

/// Pixel focal length from PTGui's millimeter facts: the sensor width is the
/// stored diagonal split with the image's own aspect ratio (square pixels):
/// `sensor_width = diagonal · w / hypot(w, h)`.
pub fn focal_length_px(lens: &PtGuiLensFacts, width: u32, height: u32) -> f64 {
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let sensor_width_mm = lens.sensor_diagonal_mm * w / (w * w + h * h).sqrt();
    lens.focal_length_mm / sensor_width_mm * w
}

/// Unproject an image pixel to a unit camera bearing (our engine convention:
/// y-up camera frame, principal point at the image center,
/// `((x − cx)/f, (cy − y)/f, 1)` normalized — mirrors
/// `render::warp::bearing_from_pixel`'s pinhole path).
fn bearing_from_pixel(x: f64, y: f64, w: u32, h: u32, f: f64) -> [f64; 3] {
    let cx = (f64::from(w) - 1.0) * 0.5;
    let cy = (f64::from(h) - 1.0) * 0.5;
    let bx = (x - cx) / f;
    let by = (cy - y) / f;
    let n = (bx * bx + by * by + 1.0).sqrt();
    [bx / n, by / n, 1.0 / n]
}

/// The bridge's geometry conversion output.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseBridgeConversion {
    /// One pose per [`PtGuiProjectFacts::images`] entry, same order.
    pub poses: Vec<CameraPose>,
    /// Shared pixel focal length derived from the lens facts.
    pub focal_length_px: f64,
    /// Control points in `.pts` order (image indices are `.pts` indices —
    /// the applier remaps them onto project indices).
    pub control_points: Vec<PtGuiControlPoint>,
    /// Mean pairwise angular residual of the converted poses against the
    /// converted control points, expressed in pixels at
    /// [`PoseBridgeConversion::focal_length_px`]. This is the convention
    /// self-check: the converted geometry must reproduce the `.pts`
    /// control-point geometry. The absolute value includes PTGui's own CP
    /// misfit (handheld/parallax datasets carry several px); an order-of-
    /// magnitude jump means the convention mapping no longer applies.
    pub mean_control_point_residual_px: f64,
    /// Skipped control point count (from the fact parse).
    pub skipped_control_points: usize,
}

/// Convert PTGui facts into our camera poses + control points and run the
/// convention self-check.
pub fn convert_ptgui_geometry(facts: &PtGuiProjectFacts) -> anyhow::Result<PoseBridgeConversion> {
    anyhow::ensure!(!facts.images.is_empty(), "no images to bridge");
    let focal = facts
        .images
        .iter()
        .map(|img| {
            let lens = facts.lenses.get(img.lens_index as usize).ok_or_else(|| {
                anyhow::anyhow!("image lens index {} out of range", img.lens_index)
            })?;
            Ok(focal_length_px(lens, img.width, img.height))
        })
        .collect::<anyhow::Result<Vec<f64>>>()?;
    // One shared focal per project is our solver model; PTGui optimizes per
    // lens, so distinct per-image focals are recorded as a mismatch rather
    // than averaged silently.
    let focal_length_px = focal[0];
    anyhow::ensure!(
        focal.iter().all(|f| (f - focal_length_px).abs() <= 1e-6),
        "per-image derived focals differ ({} px … {} px); the bridge models one shared focal",
        focal.iter().cloned().fold(f64::INFINITY, f64::min),
        focal.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
    );
    anyhow::ensure!(
        focal_length_px.is_finite() && focal_length_px > 0.0,
        "derived focal length must be positive, got {focal_length_px}"
    );

    let poses: Vec<CameraPose> = facts
        .images
        .iter()
        .map(|img| CameraPose {
            rotation: ptgui_ypr_to_rotation(img.yaw_deg, img.pitch_deg, img.roll_deg),
            focal_length_px,
            lens: None,
            ca: None,
            translation: None,
        })
        .collect();

    // Convention self-check: pairwise angular consistency of the converted
    // geometry against the converted control points.
    let mut total = 0.0f64;
    let mut count = 0usize;
    for cp in &facts.control_points {
        let (wi, wj) = {
            let ci = &facts.images[cp.image_i as usize];
            let cj = &facts.images[cp.image_j as usize];
            (
                matvec(
                    &poses[cp.image_i as usize].rotation,
                    bearing_from_pixel(
                        cp.point_i[0],
                        cp.point_i[1],
                        ci.width,
                        ci.height,
                        focal_length_px,
                    ),
                ),
                matvec(
                    &poses[cp.image_j as usize].rotation,
                    bearing_from_pixel(
                        cp.point_j[0],
                        cp.point_j[1],
                        cj.width,
                        cj.height,
                        focal_length_px,
                    ),
                ),
            )
        };
        let dot = (wi[0] * wj[0] + wi[1] * wj[1] + wi[2] * wj[2]).clamp(-1.0, 1.0);
        total += dot.acos() * focal_length_px;
        count += 1;
    }
    let mean_residual = if count > 0 { total / count as f64 } else { 0.0 };

    Ok(PoseBridgeConversion {
        poses,
        focal_length_px,
        control_points: facts.control_points.clone(),
        mean_control_point_residual_px: mean_residual,
        skipped_control_points: facts.skipped_control_points,
    })
}

// ---------------------------------------------------------------------------
// Project application
// ---------------------------------------------------------------------------

/// Output-geometry recipe the bridge writes into `project.editor`.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseBridgeEditorPlan {
    /// Panorama projection for `editor.projection`.
    pub projection: aurastitch_core::types::Projection,
    /// Full-projection canvas size for `editor.output_width/height`.
    pub canvas_width: u32,
    pub canvas_height: u32,
    /// `editor.crop_rect` (the PTGui raster box inside the canvas).
    pub crop: aurastitch_core::panorama::CropRect,
}

/// Compute the editor framing that renders `raster_w × raster_h` pixels of
/// PTGui's panorama at PTGui's own pixel scale (`f_out = raster_w / hfov`).
///
/// Cylindrical recipe: the full-360° canvas at that scale
/// (`canvas_w = 2π·f_out`, rounded up to even so the yaw-0 center falls
/// exactly between two pixel columns), height = the raster height (even);
/// the crop is centered, so `u = 0.5` (PTGui yaw 0) and `v = 0.5` (PTGui
/// pitch 0, the horizon) land exactly at the crop center. Rectilinear: the
/// canvas IS the raster at `editor.rectilinear_hfov_deg = hfov`.
pub fn plan_editor_geometry(
    facts: &PtGuiProjectFacts,
    raster_w: u32,
    raster_h: u32,
) -> anyhow::Result<PoseBridgeEditorPlan> {
    anyhow::ensure!(raster_w >= 2 && raster_h >= 2, "raster size must be >= 2");
    let even = |v: u32| v + (v & 1);
    match facts.panorama.projection.as_str() {
        "cylindrical" => {
            anyhow::ensure!(
                facts.panorama.hfov_deg > 0.0 && facts.panorama.hfov_deg < 360.0,
                "cylindrical hfov must be in (0, 360), got {}",
                facts.panorama.hfov_deg
            );
            let f_out = f64::from(raster_w) / facts.panorama.hfov_deg.to_radians();
            // Round away from zero to even: the ceiling keeps the canvas at
            // or above PTGui's angular scale (<= 0.02% off for panorama
            // rasters) and the even value centers the crop exactly.
            let canvas_w = even((std::f64::consts::TAU * f_out).ceil() as u32);
            let canvas_h = even(raster_h);
            let crop_x = (canvas_w - raster_w) / 2;
            let crop_y = (canvas_h - raster_h) / 2;
            Ok(PoseBridgeEditorPlan {
                projection: aurastitch_core::types::Projection::Cylindrical,
                canvas_width: canvas_w,
                canvas_height: canvas_h,
                crop: aurastitch_core::panorama::CropRect {
                    x: crop_x,
                    y: crop_y,
                    width: raster_w,
                    height: raster_h,
                },
            })
        }
        other => anyhow::bail!(
            "unsupported PTGui panorama projection '{other}' (verified: {:?})",
            PTGUI_PANO_PROJECTION_VERIFIED
        ),
    }
}

/// Apply the bridge to `project`: convert PTGui control points into project
/// control points (image indices remapped), inject the poses as the
/// persisted camera solution, and write the editor framing.
///
/// `project_dir` resolves image paths for content-hash materialization (the
/// inputs hash must cover the same hashes the render pipeline refreshes —
/// see the AGENTS gotcha on path-vs-content mismatches).
///
/// The project must already contain the same images as the `.pts` (matched
/// by filename, falling back to equal-count index order only when every
/// filename matches).
pub fn apply_ptgui_poses(
    project: &mut AuraProjectV1,
    project_dir: &std::path::Path,
    facts: &PtGuiProjectFacts,
    conversion: &PoseBridgeConversion,
    editor_plan: &PoseBridgeEditorPlan,
) -> anyhow::Result<PtGuiPoseBridgeReport> {
    anyhow::ensure!(!project.images.is_empty(), "target project has no images");
    // Match .pts images to project images by filename (basename on both
    // sides: sanitized .pts files may store multi-segment relative paths,
    // e.g. the multiband fixture's `../../private/tmp/.../boat1.jpg`).
    let mut pts_to_project: Vec<Option<usize>> = vec![None; facts.images.len()];
    let mut unmatched_pts = Vec::new();
    for (pts_idx, pts_img) in facts.images.iter().enumerate() {
        let Some(want) = pts_img
            .filename
            .as_deref()
            .map(std::path::Path::new)
            .and_then(std::path::Path::file_name)
            .and_then(|n| n.to_str())
        else {
            unmatched_pts.push((pts_idx, "<no filename>".to_string()));
            continue;
        };
        let matches: Vec<usize> = project
            .images
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.image
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(want))
            })
            .map(|(i, _)| i)
            .collect();
        match matches.as_slice() {
            [only] => pts_to_project[pts_idx] = Some(*only),
            [] => unmatched_pts.push((pts_idx, want.to_string())),
            _ => anyhow::bail!(
                "PTGui image '{want}' matches multiple project images; rename to disambiguate"
            ),
        }
    }
    if !unmatched_pts.is_empty() {
        anyhow::bail!(
            "PTGui images not found in the project (matched by filename): {}",
            unmatched_pts
                .iter()
                .map(|(i, n)| format!("[{}] {n}", i))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    anyhow::ensure!(
        pts_to_project.iter().all(Option::is_some),
        "internal: unmatched image after filename match"
    );
    // Every project image must be covered too (the .pts is the solved truth;
    // extra project images would render unposed).
    let mut covered = vec![false; project.images.len()];
    for proj_idx in pts_to_project.iter().flatten() {
        covered[*proj_idx] = true;
    }
    if let Some(extra) = covered.iter().position(|c| !c) {
        anyhow::bail!(
            "project image '{}' has no PTGui counterpart; the .pts and project must cover the same images",
            project.images[extra].image.path.display()
        );
    }

    // Control points in project index space.
    let points: Vec<ControlPoint> = conversion
        .control_points
        .iter()
        .enumerate()
        .map(|(k, cp)| ControlPoint {
            id: Some(format!("ptgui_{k}")),
            image_i: pts_to_project[cp.image_i as usize].unwrap_or(0) as u32,
            image_j: pts_to_project[cp.image_j as usize].unwrap_or(0) as u32,
            point_i: cp.point_i,
            point_j: cp.point_j,
            enabled: Some(true),
            weight: Some(1.0),
        })
        .collect();
    project.control_points = Some(ControlPoints::V1(ControlPointsV1 { version: 1, points }));

    // Materialize content hashes first (align parity): the inputs hash must
    // match what the render pipeline sees after its own hash refresh. The
    // v2 full-content algorithm is used, and legacy v1 prefix
    // digests are upgraded here so the freshly built solution stays valid
    // across the pipeline's migration refresh.
    for img in &mut project.images {
        if img.image.content_hash.is_none()
            || img.image.hash_algorithm != crate::HASH_ALGORITHM_FULL_V2
        {
            let abs = project_dir.join(&img.image.path);
            if let Ok(h) = crate::compute_image_hash_v2(&abs) {
                // Record the stat of the bytes JUST hashed so the persisted
                // solution survives the refresh's warm metadata-hint path.
                let (mtime, size) = match std::fs::metadata(&abs) {
                    Ok(m) => (
                        m.modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| crate::image_mtime_key(&d)),
                        Some(m.len()),
                    ),
                    Err(_) => (None, None),
                };
                crate::record_image_hash_v2(&mut img.image, h, mtime, size);
            }
        }
    }

    // Poses in project.images order, persisted as the camera solution. The
    // solution's inputs hash is computed over the project as it now stands
    // (converted CPs + hashes), so the render path accepts it as matching
    // and skips BA.
    let cameras: Vec<CameraPose> = project
        .images
        .iter()
        .enumerate()
        .map(|(proj_idx, _)| {
            let pts_idx = pts_to_project
                .iter()
                .position(|p| *p == Some(proj_idx))
                .expect("matched images cover the project");
            conversion.poses[pts_idx].clone()
        })
        .collect();
    let solution = crate::build_camera_solution(
        project,
        &cameras,
        PTGUI_POSE_BRIDGE_SOLVER,
        conversion.mean_control_point_residual_px,
    )
    .ok_or_else(|| anyhow::anyhow!("pose count does not match the project images"))?;
    project.camera_solution = Some(solution);

    // Editor framing (ADR-0004: authored project state, not render-path).
    project.editor.projection = editor_plan.projection;
    project.editor.output_width = editor_plan.canvas_width;
    project.editor.output_height = editor_plan.canvas_height;
    project.editor.crop_rect = Some(editor_plan.crop);
    project.editor.global_yaw_deg = 0.0;
    project.editor.global_pitch_deg = 0.0;
    project.editor.global_roll_deg = 0.0;
    project.editor.view_offset_u = 0.0;
    project.editor.view_offset_v = 0.0;

    // Lens notes: what the bridge deliberately did not convert.
    let mut lens_notes = Vec::new();
    for (idx, lens) in facts.lenses.iter().enumerate() {
        if lens.distortion_abc.iter().any(|c| c.abs() > 0.0) {
            lens_notes.push(format!(
                "lens[{idx}]: PTGui distortion a/b/c = [{:e}, {:e}, {:e}] recorded, not converted \
                 (different polynomial family/gauge; residual term in the calibration)",
                lens.distortion_abc[0], lens.distortion_abc[1], lens.distortion_abc[2]
            ));
        }
        if lens.shift_longside.abs() > 0.0 || lens.shift_shortside.abs() > 0.0 {
            lens_notes.push(format!(
                "lens[{idx}]: PTGui shift ({:.3e}, {:.3e}) recorded, not converted",
                lens.shift_longside, lens.shift_shortside
            ));
        }
    }
    if facts
        .panorama
        .outputcrop
        .iter()
        .any(|&v| (v - 1.0).abs() > 1e-9 && v.abs() > 1e-9)
        || (facts.panorama.outputcrop[0].abs() > 1e-9 || facts.panorama.outputcrop[1].abs() > 1e-9)
    {
        lens_notes.push(format!(
            "panoramaparams.outputcrop = {:?} is not the identity crop; the bridge crops to the \
             raster size instead",
            facts.panorama.outputcrop
        ));
    }

    Ok(PtGuiPoseBridgeReport {
        solver: PTGUI_POSE_BRIDGE_SOLVER.to_string(),
        image_count: project.images.len(),
        control_point_count: conversion.control_points.len(),
        skipped_control_points: conversion.skipped_control_points,
        mean_control_point_residual_px: conversion.mean_control_point_residual_px,
        focal_length_px: conversion.focal_length_px,
        editor: editor_plan.clone(),
        lens_notes,
    })
}

/// What the bridge did (printed by the CLI, asserted by tests).
#[derive(Debug, Clone, PartialEq)]
pub struct PtGuiPoseBridgeReport {
    pub solver: String,
    pub image_count: usize,
    pub control_point_count: usize,
    pub skipped_control_points: usize,
    pub mean_control_point_residual_px: f64,
    pub focal_length_px: f64,
    pub editor: PoseBridgeEditorPlan,
    pub lens_notes: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal v33-shaped `.pts` (synthetic; header + payload shapes mirror
    /// the real PTGui 12.27 files).
    fn sample_pts() -> String {
        r#"{
            "$schema": "https://www.ptgui.com/schemas/project_v33.schema.json",
            "contenttype": "com.ptgui.project",
            "software": "PTGui 12.27",
            "fileversion": 33,
            "compatibleversion": 6,
            "compatibleapplication": "PTGui 11",
            "project": {
                "globallenses": [{
                    "lens": {
                        "params": {
                            "projection": "rectilinear",
                            "focallength": 26.049571885186552,
                            "theoreticalfocallength": null,
                            "croprectanglesize": null,
                            "a": 0.018145245548481022,
                            "b": -0.05216817193135594,
                            "c": 0.04769448186755771,
                            "sensordiagonal": 26.681079438434,
                            "mirrored": false
                        }
                    },
                    "shift": {"params": {"longside": -0.0022348904329195407, "shortside": 0.003800697578262845}}
                }],
                "imagegroups": [
                    {"size": [768, 512],
                     "position": {"params": {"yaw": -44.737463311329066, "pitch": 1.4337379114588487, "roll": -1.4640014275319118}},
                     "globallens": 0,
                     "images": [{"filename": "a.jpg"}]},
                    {"size": [768, 512],
                     "position": {"params": {"yaw": -30.6877, "pitch": 1.9825, "roll": -0.8721}},
                     "globallens": 0,
                     "images": [{"filename": "b.jpg"}]}
                ],
                "controlpoints": [],
                "panoramaparams": {
                    "hfov": 136.0561825609434,
                    "vfov": 43.34310531616211,
                    "projection": "cylindrical",
                    "outputcrop": [0, 0, 1, 1]
                }
            }
        }"#.to_string()
    }

    fn parse(sample: &str) -> PtGuiProjectFacts {
        let doc = PtsDocument::from_str(sample).expect("envelope parses");
        read_ptgui_project_facts(&doc).expect("facts parse")
    }

    #[test]
    fn parses_facts_from_v33_shape() {
        let facts = parse(&sample_pts());
        assert_eq!(facts.images.len(), 2);
        assert!((facts.images[0].yaw_deg - -44.737463311329066).abs() < 1e-12);
        assert_eq!(facts.images[0].width, 768);
        assert_eq!(facts.images[0].filename.as_deref(), Some("a.jpg"));
        assert_eq!(facts.lenses.len(), 1);
        assert_eq!(facts.lenses[0].projection, "rectilinear");
        assert!((facts.lenses[0].distortion_abc[0] - 0.018145245548481022).abs() < 1e-15);
        assert!((facts.lenses[0].shift_longside + 0.0022348904329195407).abs() < 1e-15);
        assert_eq!(facts.panorama.projection, "cylindrical");
        assert!(facts.control_points.is_empty());
        assert_eq!(facts.skipped_control_points, 0);
    }

    /// Project a world direction into image `idx` through the converted pose
    /// (engine pinhole convention); test-only helper that generates
    /// self-consistent control points for the convention self-check.
    fn project_dir(
        poses: &[CameraPose],
        sizes: &[(u32, u32)],
        f: f64,
        idx: usize,
        w: [f64; 3],
    ) -> Option<[f64; 2]> {
        let r = &poses[idx].rotation;
        let v = [
            r[0][0] * w[0] + r[1][0] * w[1] + r[2][0] * w[2],
            r[0][1] * w[0] + r[1][1] * w[1] + r[2][1] * w[2],
            r[0][2] * w[0] + r[1][2] * w[1] + r[2][2] * w[2],
        ];
        if v[2] <= 1e-9 {
            return None;
        }
        let (iw, ih) = sizes[idx];
        let cx = (f64::from(iw) - 1.0) * 0.5;
        let cy = (f64::from(ih) - 1.0) * 0.5;
        let x = cx + f * v[0] / v[2];
        let y = cy - f * v[1] / v[2];
        if x < 0.0 || y < 0.0 || x > f64::from(iw - 1) || y > f64::from(ih - 1) {
            return None;
        }
        Some([x, y])
    }

    /// Inject generated-consistent control points into a sample `.pts` (the
    /// same world direction observed from both cameras).
    fn sample_with_generated_cps() -> String {
        let facts = parse(&sample_pts());
        let conv = convert_ptgui_geometry(&facts).expect("converts");
        let sizes: Vec<(u32, u32)> = facts.images.iter().map(|i| (i.width, i.height)).collect();
        let mut cps = Vec::new();
        for yaw_off in [-3.0f64, -1.0, 0.0, 1.0, 3.0] {
            // Directions midway between the two camera forwards, ± a few
            // degrees; both cameras must see them (yaws −44.7 / −30.7 at
            // ~46° hfov overlap around yaw ≈ −37.7).
            let lon = (-37.7 + yaw_off).to_radians();
            let el = 0.02f64;
            let w = [lon.sin() * el.cos(), el.sin(), lon.cos() * el.cos()];
            let (Some(pi), Some(pj)) = (
                project_dir(&conv.poses, &sizes, conv.focal_length_px, 0, w),
                project_dir(&conv.poses, &sizes, conv.focal_length_px, 1, w),
            ) else {
                continue;
            };
            cps.push(format!(
                r#"{{"t": 0, "0": [0, 0, {:.6}, {:.6}], "1": [1, 0, {:.6}, {:.6}]}}"#,
                pi[0], pi[1], pj[0], pj[1]
            ));
        }
        assert!(cps.len() >= 3, "expected generated CPs, got {cps:?}");
        sample_pts().replace(
            "\"controlpoints\": []",
            &format!("\"controlpoints\": [{}]", cps.join(",")),
        )
    }

    /// The stored millimeter facts must convert to the pixel focal the real
    /// fixture validates (768×512 at 26.05 mm / 26.68 mm diagonal ≈ 901 px).
    #[test]
    fn focal_derivation_matches_fixture_numbers() {
        let facts = parse(&sample_pts());
        let f = focal_length_px(&facts.lenses[0], 768, 512);
        assert!((f - 901.174).abs() < 0.01, "focal {f}");
    }

    /// Identity angles must map to the identity rotation (PTGui yaw 0 /
    /// pitch 0 looks along our +z with y up).
    #[test]
    fn identity_angles_map_to_identity_rotation() {
        let r = ptgui_ypr_to_rotation(0.0, 0.0, 0.0);
        for (i, row) in r.iter().enumerate() {
            for (j, cell) in row.iter().enumerate() {
                assert!((cell - if i == j { 1.0 } else { 0.0 }).abs() < 1e-12);
            }
        }
    }

    /// Yaw is the azimuth and pitch the elevation of the optical axis,
    /// whatever the other angles are (the reverse composition order tilts a
    /// yawed camera sideways instead of up).
    #[test]
    fn yaw_and_pitch_are_azimuth_and_elevation() {
        for (yaw, pitch, roll) in [(90.0f64, 30.0f64, 0.0), (-135.0, -20.0, 15.0)] {
            let forward = matvec(&ptgui_ypr_to_rotation(yaw, pitch, roll), [0.0, 0.0, 1.0]);
            let (sy, cy) = yaw.to_radians().sin_cos();
            let (sp, cp) = pitch.to_radians().sin_cos();
            for (got, want) in forward.iter().zip([sy * cp, sp, cy * cp]) {
                assert!((got - want).abs() < 1e-12, "{forward:?}");
            }
        }
    }

    /// Convention probe: pure yaw must rotate the camera's forward axis
    /// toward world +x for POSITIVE PTGui yaw (PTGui yaw grows to the
    /// right, our +x is right of +z in the y-up world).
    #[test]
    fn positive_yaw_looks_right() {
        let r = ptgui_ypr_to_rotation(10.0, 0.0, 0.0);
        let forward = matvec(&r, [0.0, 0.0, 1.0]);
        assert!(forward[0] > 0.0, "forward {forward:?} must tilt toward +x");
        assert!(forward[2] > 0.0);
    }

    /// Positive PTGui pitch (camera up) must point the camera's forward axis
    /// ABOVE the horizon in our y-up world.
    #[test]
    fn positive_pitch_looks_up() {
        let r = ptgui_ypr_to_rotation(0.0, 10.0, 0.0);
        let forward = matvec(&r, [0.0, 0.0, 1.0]);
        assert!(forward[1] > 0.0, "forward {forward:?} must tilt toward +y");
    }

    /// Roll: positive PTGui roll rotates the camera's right axis downward
    /// (clockwise camera tilt as seen by the photographer) — the sign pinned
    /// empirically; assert the camera x-axis reaction.
    #[test]
    fn positive_roll_tilts_camera_right_axis_down() {
        let r = ptgui_ypr_to_rotation(0.0, 0.0, 10.0);
        let right = matvec(&r, [1.0, 0.0, 0.0]);
        assert!(right[1] < 0.0, "right axis {right:?} must dip below +y");
    }

    #[test]
    fn skips_unverified_control_point_types() {
        let sample = sample_with_generated_cps().replacen("\"t\": 0", "\"t\": 5", 1);
        let facts = parse(&sample);
        assert_eq!(facts.skipped_control_points, 1);
        assert_eq!(
            facts.control_points.len(),
            sample.matches("\"t\": 0").count()
        );
    }

    /// The converted fixture geometry must reproduce the .pts control-point
    /// geometry within numerical noise (the self-check CPs are generated
    /// FROM the converted poses), and a wrong-sign pose convention must be
    /// rejected by orders of magnitude.
    #[test]
    fn convention_self_check_bounded_on_synthetic_fixture() {
        let facts = parse(&sample_with_generated_cps());
        let conv = convert_ptgui_geometry(&facts).expect("converts");
        assert!(
            conv.mean_control_point_residual_px < 1.0,
            "self-check residual {} px must be numerical noise for generated CPs",
            conv.mean_control_point_residual_px
        );
        assert_eq!(conv.poses.len(), 2);
        assert!(conv.poses.iter().all(|p| p.lens.is_none()));
        assert_eq!(conv.poses[0].focal_length_px, conv.focal_length_px);

        // Wrong-convention probe: negate the stored yaw (the sign error the
        // real-fixture sweep rejected ~100x) and confirm the self-check
        // screams.
        let mut flipped = facts.clone();
        for img in &mut flipped.images {
            img.yaw_deg = -img.yaw_deg;
        }
        let bad = convert_ptgui_geometry(&flipped).expect("converts");
        assert!(
            bad.mean_control_point_residual_px > 100.0,
            "wrong-sign convention must fail the self-check, got {} px",
            bad.mean_control_point_residual_px
        );
    }

    #[test]
    fn rejects_unverified_pano_projection() {
        let sample = sample_pts().replace("\"cylindrical\"", "\"vedutismo\"");
        let doc = PtsDocument::from_str(&sample).unwrap();
        let err = read_ptgui_project_facts(&doc).unwrap_err();
        assert!(err
            .to_string()
            .contains("unsupported PTGui panorama projection"));
    }

    #[test]
    fn rejects_unverified_lens_projection() {
        let sample = sample_pts().replace("\"rectilinear\"", "\"fullframefisheye\"");
        let doc = PtsDocument::from_str(&sample).unwrap();
        let err = read_ptgui_project_facts(&doc).unwrap_err();
        assert!(err
            .to_string()
            .contains("unsupported PTGui lens projection"));
    }

    /// Editor plan for the real fixture geometry: raster 2140×716 on a
    /// 136.056° cylindrical output → the even full-cylinder canvas with the
    /// crop centered on yaw 0 / pitch 0.
    #[test]
    fn editor_plan_matches_r67_recipe() {
        let facts = parse(&sample_pts());
        let plan = plan_editor_geometry(&facts, 2140, 716).expect("plan");
        assert_eq!(
            plan.projection,
            aurastitch_core::types::Projection::Cylindrical
        );
        assert_eq!(plan.canvas_width, 5664);
        assert_eq!(plan.canvas_height, 716);
        assert_eq!(plan.crop.x, 1762);
        assert_eq!(plan.crop.y, 0);
        assert_eq!(plan.crop.width, 2140);
        assert_eq!(plan.crop.height, 716);
        // The crop center must land exactly on canvas center (yaw 0).
        let center_x = f64::from(plan.crop.x) + f64::from(plan.crop.width) / 2.0;
        assert!((center_x - f64::from(plan.canvas_width) / 2.0).abs() < 0.5);
    }

    #[test]
    fn rejects_non_positive_raster() {
        let facts = parse(&sample_pts());
        assert!(plan_editor_geometry(&facts, 0, 716).is_err());
    }
}
