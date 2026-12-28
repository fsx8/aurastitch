//! Frame-fixture generator for the panorama editor.
//!
//! Emits the deterministic engine-side inputs the GL-parity e2e suite
//! (`crates/aurastitch-tauri/e2e/pe-gl-parity.spec.ts`) compares the live
//! WebGL2 renderer against:
//!
//! - 3 shared synthetic source images (512×256 PNG: smooth horizontal
//!   gradient + per-image tint + high-contrast marker columns so warp
//!   direction and sampling shifts are visible),
//! - 45 project variants: 39 base cases (13 projections × 3 lens kinds) +
//!   2 view-offset variants + 3 fisheye-INPUT cases (ADR-0022: the
//!   equidistant lens on the poses — the renderer's model-dispatch parity
//!   target) + 1 case with overexposed sources and per-image gains (clipped
//!   white under gains below one), with hand-built identity-roll camera solutions (yaw
//!   −30°/0°/+30°) whose `inputs_hash` matches the project, so the preview
//!   render honors the stored poses and skips BA
//!   (`mean_reprojection_error_px` sentinel asserts that),
//! - one engine preview PNG per case rendered through the unmodified
//!   `Pipeline::stitch_preview` path at the editor's 512×256 output size
//!   (pure feather blend: blend=feather radius 0, exposure compensation and
//!   seam and HDR post-process off) — the blended-mode parity reference,
//! - one single-image ("solo0") engine preview per case — the warped-mode
//!   parity reference. The engine has no unblended last-on-top mosaic mode,
//!   but for a sole contributing image the feather blend normalizes back to
//!   the exact warp, which is precisely what the live renderer's warped mode
//!   draws for that image (the spec hides the other layers via the
//!   production Scene visibility path),
//! - a manifest with the per-case solved gains (exposure compensation is off;
//!   the residual white-balance fold at 6500 K is mirrored to the renderer
//!   through the production `editor_get_render_extras` path so both sides
//!   apply byte-identical gains).
//!
//! Regenerate with:
//! `cargo run -p aurastitch-tests --bin pe_frame_fixtures`
//! (writes `crates/aurastitch-tauri/e2e/__fixtures__/gl-parity/`).
//!
//! The committed files are freshness-gated by the `pe_frame_fixtures_fresh`
//! test in this bin (runs in the regular `cargo test -p aurastitch-tests`
//! job): a render-semantics change that alters any engine frame fails the
//! suite until the fixtures are regenerated intentionally.

use anyhow::{bail, Context, Result};
use aurastitch_core::lens::{FisheyeCircleParams, FisheyeFormat, LensParams};
use aurastitch_core::types::{CameraPose, Projection};
use aurastitch_project::{
    build_camera_solution, compute_image_hash_v2, AuraProjectV1, ImageRef, ProjectImageV1,
    HASH_ALGORITHM_FULL_V2,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const FIXTURES_REL_DIR: &str = "../aurastitch-tauri/e2e/__fixtures__/gl-parity";

/// Source-image size in pixels (shared by all three synthetic photos).
const IMG_W: u32 = 512;
const IMG_H: u32 = 256;
/// Editor output (canvas + engine preview) size per case.
const OUT_W: u32 = 512;
const OUT_H: u32 = 256;
/// Pinhole focal / radtan fx=fy at the 512×256 source size: ≈54° horizontal
/// FoV, so the three cameras overlap and the blended reference exercises the
/// feather mix while magnifying projections (rectilinear 60°) still sample the
/// source above 1:1 (exposes sub-pixel sampling drift).
const FOCAL_PX: f64 = 500.0;
/// Camera yaw placement (degrees), identity roll, horizon level.
const YAW_DEG: [f64; 3] = [-30.0, 0.0, 30.0];

/// Pose ring (yaw_deg, pitch_deg) per projection: the same three-way spread,
/// oriented so the footprints land inside each projection's canvas.
fn pose_ring(projection: Projection) -> [(f64, f64); 3] {
    match projection {
        // Transverse projections swap the roles of yaw and pitch (the inner
        // equirectangular/cylindrical/mercator reads the rotated frame), so
        // the three cameras spread along pitch.
        Projection::TransverseEquirectangular
        | Projection::TransverseCylindrical
        | Projection::TransverseMercator => [(0.0, -30.0), (0.0, 0.0), (0.0, 30.0)],
        // Transverse vedutismo is a gnomonic view toward world +Y and
        // stereographic-down is the stereographic frame rolled toward −Y:
        // only cameras pointing near that pole land on the canvas.
        Projection::TransverseVedutismo => [(0.0, 60.0), (0.0, 90.0), (0.0, 120.0)],
        Projection::StereographicDown => [(0.0, -60.0), (0.0, -90.0), (0.0, -120.0)],
        _ => [(-30.0, 0.0), (0.0, 0.0), (30.0, 0.0)],
    }
}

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

/// Lens kinds exercised per projection (pinhole + radtan with
/// mild and strong k1). `pinhole` leaves `lens: None`; radtan kinds set the
/// same LensParams on every pose of the case.
const LENS_KINDS: [&str; 3] = ["pinhole", "mildk1", "strongk1"];

fn lens_params(kind: &str) -> Option<LensParams> {
    match kind {
        "pinhole" => None,
        // Mild positive barrel: the radtan path with a realistic coefficient.
        "mildk1" => Some(LensParams {
            fx: FOCAL_PX,
            fy: FOCAL_PX,
            cx: (IMG_W as f64 - 1.0) * 0.5,
            cy: (IMG_H as f64 - 1.0) * 0.5,
            k1: 0.15,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        }),
        // Strong negative k1.
        "strongk1" => Some(LensParams {
            fx: FOCAL_PX,
            fy: FOCAL_PX,
            cx: (IMG_W as f64 - 1.0) * 0.5,
            cy: (IMG_H as f64 - 1.0) * 0.5,
            k1: -0.3,
            k2: 0.0,
            k3: 0.0,
            p1: 0.0,
            p2: 0.0,
            ..LensParams::from_image_size_default(1, 1)
        }),
        // ADR-0022 equidistant INPUT fisheye (circular 180°): f_eq derived
        // from the inscribed circle of the 512×256 frame (r = 128,
        // f_eq = 128/(π/2)), so the source corners sit OUTSIDE the image
        // circle and must contribute nothing on the canvas — the renderer's
        // model dispatch and the θ > fov/2 coverage cull are the parity
        // target (the engine side is model-aware through the same LensParams).
        "fisheye" => Some(LensParams::from_fisheye_circle(
            IMG_W,
            IMG_H,
            FisheyeCircleParams {
                format: FisheyeFormat::Circular,
                fov_deg: 180.0,
                fisheye_factor: 0.0,
            },
        )),
        other => panic!("unknown lens kind {other}"),
    }
}

/// Deterministic synthetic photo: smooth horizontal gradient × vertical ramp,
/// per-image channel tint, high-contrast marker columns (warp/sampling-shift
/// beacons that survive moderate minification), and a soft brightness band so
/// bilinear footprints show.
fn synthetic_image_bytes(index: usize) -> Result<Vec<u8>> {
    let tints: [[f64; 3]; 3] = [
        [1.0, 0.72, 0.55], // warm
        [0.62, 1.0, 0.66], // green
        [0.58, 0.74, 1.0], // cool
    ];
    let tint = tints[index % 3];
    let mut img = image::RgbImage::new(IMG_W, IMG_H);
    for y in 0..IMG_H {
        for x in 0..IMG_W {
            let fx = x as f64 / (IMG_W as f64 - 1.0);
            let fy = y as f64 / (IMG_H as f64 - 1.0);
            // Smooth monotonic base gradient (visible warp in any projection).
            let base = 70.0 + 140.0 * fx;
            let band = 18.0 * (2.0 * std::f64::consts::PI * (2.0 * fy + 0.25 * fx)).sin();
            let marker = if (192..196).contains(&x) {
                -55.0
            } else if (320..324).contains(&x) && y % 16 < 8 {
                -40.0
            } else {
                0.0
            };
            let v = (base + band + marker).clamp(0.0, 255.0);
            let rgb = [
                (v * tint[0]).round().clamp(0.0, 255.0) as u8,
                (v * tint[1]).round().clamp(0.0, 255.0) as u8,
                (v * tint[2]).round().clamp(0.0, 255.0) as u8,
            ];
            img.put_pixel(x, y, image::Rgb(rgb));
        }
    }
    let mut bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(std::io::Cursor::new(&mut bytes));
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        IMG_W,
        IMG_H,
        image::ExtendedColorType::Rgb8,
    )
    .context("encode fixture image")?;
    Ok(bytes)
}

/// The same photo much brighter, with a blown-out band along the top:
/// clipped white, a ramp toward it, and tinted areas with one or two clipped
/// channels.
fn overexposed_image_bytes(index: usize) -> Result<Vec<u8>> {
    let mut img = image::load_from_memory(&synthetic_image_bytes(index)?)
        .context("decode fixture image")?
        .to_rgb8();
    for (x, y, p) in img.enumerate_pixels_mut() {
        if y < IMG_H * 3 / 8 {
            // Clips from two thirds of the width on.
            let v = 170.0 + 85.0 * (f64::from(x) / f64::from(IMG_W) * 1.5);
            *p = image::Rgb([v.min(255.0).round() as u8; 3]);
        } else {
            *p = image::Rgb(p.0.map(|v| (f64::from(v) * 1.5).min(255.0).round() as u8));
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    img.write_to(&mut bytes, image::ImageFormat::Png)
        .context("encode fixture image")?;
    Ok(bytes.into_inner())
}

fn image_file_name(index: usize) -> String {
    format!("images/gl-parity-{index}.png")
}

fn overexposed_file_name(index: usize) -> String {
    format!("images/gl-parity-clipped-{index}.png")
}

/// Every source image: path under the fixtures root and content.
fn source_images() -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for index in 0..YAW_DEG.len() {
        out.push((image_file_name(index), synthetic_image_bytes(index)?));
        out.push((
            overexposed_file_name(index),
            overexposed_image_bytes(index)?,
        ));
    }
    Ok(out)
}

/// Per-image gains of the clipped-white case. Image 0 stays at one, so its
/// solo reference has the same white as the three-image frame.
const CLIPPED_CASE_GAINS: [[f32; 3]; 3] = [[1.0; 3], [0.6; 3], [0.8, 0.75, 0.7]];

/// Neutral photometric/post-process project: the engine preview must be a pure
/// feather blend of the warped images (what the live renderer's blended mode
/// ports), so every compensating stage is explicitly off. `keep` selects the
/// subset of source images (the solo warped reference keeps only image 0).
fn fixture_project(
    projection: Projection,
    lens_kind: &str,
    images_dir: &Path,
    keep: &[usize],
    clipped: bool,
) -> Result<AuraProjectV1> {
    let mut project = blank_fixture_project();
    project.editor.projection = projection;
    if clipped {
        // Per-image gains only count with compensation on. Every image has
        // one, so nothing is solved.
        project.photometric.exposure_comp = "on".to_string();
    }
    project.editor.output_width = OUT_W;
    project.editor.output_height = OUT_H;
    // Per-projection sensible FoV: rectilinear 60° keeps the ±30° cameras on
    // the canvas; the value is unused by the other projections (kept at the
    // editor default).
    project.editor.rectilinear_hfov_deg = Some(if projection == Projection::Rectilinear {
        60.0
    } else {
        90.0
    });

    for index in keep {
        let rel = if clipped {
            overexposed_file_name(*index)
        } else {
            image_file_name(*index)
        };
        let abs = images_dir.join(&rel);
        // v2 full-content identity: the persisted solution's
        // inputs hash must survive the pipeline's hash refresh unchanged.
        let hash = compute_image_hash_v2(&abs)
            .with_context(|| format!("hash fixture image {}", abs.display()))?;
        project.images.push(ProjectImageV1 {
            id: *index as u32,
            image: ImageRef {
                path: PathBuf::from(rel),
                content_hash: Some(hash),
                hash_algorithm: HASH_ALGORITHM_FULL_V2.to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            exposure_gain_rgb: clipped.then(|| CLIPPED_CASE_GAINS[*index]),
            ..default_image_fields()
        });
    }

    let cameras: Vec<CameraPose> = keep
        .iter()
        .map(|index| {
            let (yaw, pitch) = pose_ring(projection)[*index];
            CameraPose {
                rotation: aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
                    yaw, pitch, 0.0,
                )
                .into(),
                focal_length_px: FOCAL_PX,
                lens: lens_params(lens_kind),
                ca: None,
                translation: None,
            }
        })
        .collect();
    project.camera_solution = build_camera_solution(
        &project,
        &cameras,
        "pe-frame-fixtures:hand-built",
        // Sentinel: echoed verbatim when the render honors the stored solution.
        0.0,
    );
    Ok(project)
}

fn default_image_fields() -> ProjectImageV1 {
    ProjectImageV1 {
        id: 0,
        image: ImageRef {
            path: PathBuf::new(),
            content_hash: None,
            hash_algorithm: "sha256-first-1mb".to_string(),
            hash_mtime: None,
            hash_size: None,
        },
        exif: None,
        source_metadata: None,
        camera_metadata_override: None,
        lens_group_id: None,
        exposure_group_id: None,
        wb_group_id: None,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0.0,
        enabled: true,
        viewpoint_correction: false,
        priority: 0,
        blend_priority: 100,
        exposure_gain_rgb: None,
        bracket_id: None,
        exposure_value: None,
        embedded_lens_profile: None,
        unplaced: None,
    }
}

/// Minimal valid project: neutral photometric (blend=feather, radius 0,
/// exposure comp + seam + deghost + localwarp + HDR off), no control points,
/// srgb in/out. Mirrors the desktop `blank_project()` shape.
fn blank_fixture_project() -> AuraProjectV1 {
    let mut project = AuraProjectV1 {
        version: 1,
        created_at: None,
        app_version: None,
        stitch_mode: aurastitch_core::types::StitchMode::Panorama,
        planar: Default::default(),
        images: Vec::new(),
        lens_groups: Vec::new(),
        lens_group_camera_overrides: std::collections::BTreeMap::new(),
        lens_profiles: Vec::new(),
        lens_profile_bindings: std::collections::BTreeMap::new(),
        lens_db_decisions: std::collections::BTreeMap::new(),
        response_curves: Vec::new(),
        lens_group_response_curves: std::collections::BTreeMap::new(),
        image_response_curves: std::collections::BTreeMap::new(),
        optimize: None,
        sequence: None,
        control_points: None,
        masks: std::collections::BTreeMap::new(),
        control_point_assistant: Default::default(),
        patches: Vec::new(),
        rig: None,
        stereo: None,
        photometric: aurastitch_project::PhotometricSettingsV1::default(),
        color_management: Default::default(),
        output: aurastitch_project::OutputSettingsV1::default(),
        metadata: aurastitch_project::ProjectMetadataV1::default(),
        metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
        editor: aurastitch_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: aurastitch_project::EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    };
    // The engine preview must be the pure feather blend the live renderer
    // ports (weights.ts): hard weights, no seam ownership, no exposure
    // compensation, no HDR post-process. White balance stays at the neutral
    // 6500 K default; its residual gain fold is mirrored to the renderer via
    // the manifest (production RenderExtras path).
    project.photometric.blend = "feather".to_string();
    project.photometric.feather_radius = 0;
    project.photometric.exposure_fusion = false;
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.seam = "off".to_string();
    project.photometric.wb_kelvin = 6500;
    project.photometric.wb_tint = 0.0;
    // Parity captures render the bare mosaic: no alignment-grid overlay
    // (the overlays live in the PE's SVG layer, never in the GL canvas, but
    // the fixture state should say so explicitly).
    project.editor_ui.overlays.grid_enabled = false;
    project
}

fn fixtures_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURES_REL_DIR)
}

/// Case list in stable order (projection-major, lens-minor).
fn all_cases() -> Vec<(Projection, &'static str)> {
    let mut cases = Vec::new();
    for projection in ALL_PROJECTIONS {
        for lens in LENS_KINDS {
            cases.push((projection, lens));
        }
    }
    cases
}

/// Offset-bearing variants: the live renderer's yaw-wrap rule must match the
/// engine's `wrap01` under non-zero view offsets, and the base grid only
/// exercises `u0 ∈ [0,1]` at zero offset (where the wrapped value never
/// crosses 1). One wrapping projection and one finite-disc projection cover
/// the shared wrap code and its vedutismo interaction. The offset is a
/// quarter-turn so `u0 + uOff` crosses 1 for the right half of the canvas.
fn all_offset_cases() -> Vec<(Projection, &'static str)> {
    vec![
        (Projection::Spherical, "pinhole"),
        (Projection::Vedutismo, "pinhole"),
    ]
}

/// Fisheye-INPUT variants (ADR-0022): the same hand-built pose ring with an
/// equidistant-fisheye lens on every pose — the renderer's lens-model
/// dispatch (shader + TS boundary functions) against the model-aware engine
/// preview. Output projections stay the legacy suite's job; these cover the
/// wrapping default view (spherical), the canonical output-fisheye pairing
/// (circular_fisheye), and the finite defish-style view (rectilinear).
/// Appended AFTER the legacy cases so every pre-existing artifact stays
/// byte-identical (manifest entries and engine PNGs).
fn all_fisheye_input_cases() -> Vec<(Projection, &'static str)> {
    vec![
        (Projection::Spherical, "fisheye"),
        (Projection::CircularFisheye, "fisheye"),
        (Projection::Rectilinear, "fisheye"),
    ]
}

/// `true` when the case name denotes an offset-bearing variant (its project
/// and solo reference carry `view_offset_u = 0.25`).
fn is_offset_case(name: &str) -> bool {
    name.ends_with("-offset")
}

fn case_name(projection: Projection, lens: &str) -> String {
    format!("{}-{}", projection_id(projection), lens)
}

/// `true` for the case with overexposed sources and per-image gains.
fn is_clipped_case(name: &str) -> bool {
    name.ends_with("-clipped")
}

/// The hand-built solution must be honored (no re-solve): the sentinel
/// mean-reprojection error is echoed verbatim only on the skip path.
fn assert_solution_honored(res: &aurastitch_pipeline::PreviewResult, name: &str) -> Result<()> {
    if res.mean_reprojection_error_px != Some(0.0) {
        bail!(
            "case {name}: stored camera solution was not honored (re-solve ran); \
             the inputs hash or pose coverage is stale"
        );
    }
    Ok(())
}

/// Mean RGB of a preview PNG (blank-detection signal, recorded in the manifest).
fn preview_mean(png: &[u8]) -> Result<f64> {
    let img = image::load_from_memory(png).context("decode preview")?;
    let (w, h) = (img.width() as f64, img.height() as f64);
    let sum: f64 = img
        .to_rgb8()
        .pixels()
        .map(|p| (p[0] as u64 + p[1] as u64 + p[2] as u64) as f64)
        .sum();
    Ok(sum / (w * h * 3.0))
}

/// Smoke check: a case must actually render content (not an empty canvas), or
/// the parity comparison would be vacuous. The threshold is deliberately low —
/// wide projections (spherical & friends cover 360°×180° with three ≈54°×28°
/// footprints) legitimately fill only a small fraction of the 512×256 canvas.
fn assert_rendered_content(mean: f64, name: &str) -> Result<()> {
    if mean < 1.0 {
        bail!("case {name}: engine preview is blank (mean rgb {mean})");
    }
    Ok(())
}

/// Build every fixture artifact in memory (fixtures-root-relative path →
/// bytes). Requires the shared source images to exist under `<root>/images/`
/// (the generator writes them first; the freshness test asserts the committed
/// ones). Renders each case through the real `Pipeline::stitch_preview` path.
fn build_artifacts(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let images_dir = root;
    let mut files = BTreeMap::new();

    // One pipeline per invocation, cache under the system temp dir: cache
    // hits must never change the rendered bytes, and a stale repo-local
    // `.aurastitch-cache` must not mask render changes (AGENTS.md gotcha).
    // The cache directory is PURGED on every invocation: its keys key on
    // project/render inputs, not on code version, so entries written by an
    // older build silently mask engine render changes in the committed
    // fixtures (this exact poisoning kept stale gl-parity fixtures
    // freshness-green across render-path changes). Regeneration is cheap;
    // correctness of the freshness gate is not negotiable.
    let cache_dir = std::env::temp_dir().join("aurastitch-pe-frame-fixtures-cache");
    if cache_dir.exists() {
        std::fs::remove_dir_all(&cache_dir)
            .with_context(|| format!("purge fixture cache {}", cache_dir.display()))?;
    }
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir);

    let mut manifest_cases = Vec::new();
    let mut all: Vec<(String, Projection, &'static str)> = all_cases()
        .into_iter()
        .map(|(p, l)| (case_name(p, l), p, l))
        .collect();
    all.extend(
        all_offset_cases()
            .into_iter()
            .map(|(p, l)| (format!("{}-offset", case_name(p, l)), p, l)),
    );
    all.extend(
        all_fisheye_input_cases()
            .into_iter()
            .map(|(p, l)| (case_name(p, l), p, l)),
    );
    all.push((
        format!("{}-clipped", case_name(Projection::Rectilinear, "pinhole")),
        Projection::Rectilinear,
        "pinhole",
    ));
    for (name, projection, lens_kind) in all {
        // Offset variants shift the view window: u0 + uOff crosses 1 on the
        // right half of the canvas, exercising the wrap rule the base grid
        // never reaches (see all_offset_cases).
        let view_offset_u = if is_offset_case(&name) { 0.25 } else { 0.0 };
        let clipped = is_clipped_case(&name);

        // Blended-mode reference: the full three-image project.
        let mut project = fixture_project(projection, lens_kind, images_dir, &[0, 1, 2], clipped)?;
        project.editor.view_offset_u = view_offset_u;
        let project_rel = format!("project-{name}.aurastitch.json");
        let project_json = serde_json::to_vec_pretty(&project).context("serialize project")?;

        let project_path = root.join(&project_rel);
        let res = pipeline
            .stitch_preview(
                &project_path,
                &project,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .with_context(|| format!("stitch_preview for case {name}"))?;
        assert_solution_honored(&res, &name)?;
        let mean = preview_mean(&res.preview_png)?;
        assert_rendered_content(mean, &name)?;
        let mean_full = (mean * 1000.0).round() / 1000.0;

        // Warped-mode reference: the same case with images 1..2 removed —
        // a sole contributor renders the exact warp (feather normalizes).
        let mut solo = fixture_project(projection, lens_kind, images_dir, &[0], clipped)?;
        solo.editor.view_offset_u = view_offset_u;
        let solo_name = format!("{name}-solo0");
        let res_solo = pipeline
            .stitch_preview(
                &root.join(format!("project-{solo_name}.aurastitch.json")),
                &solo,
                aurastitch_core::ba_backend::BaBackend::InProcess,
            )
            .with_context(|| format!("stitch_preview for case {solo_name}"))?;
        assert_solution_honored(&res_solo, &solo_name)?;
        let mean_solo = preview_mean(&res_solo.preview_png)?;
        assert_rendered_content(mean_solo, &solo_name)?;

        // Solved gains per image id (exposure comp off → the near-neutral
        // 6500 K white-balance fold only, but for the clipped case). The mock serves these through the
        // production `editor_get_render_extras` shape so the live renderer
        // applies exactly what the engine applied.
        let mut gains = serde_json::Map::new();
        for (position, img_info) in project.images.iter().enumerate() {
            let Some(gain) = res.exposure.gains.get(position) else {
                bail!("case {name}: no solved gain for image {}", img_info.id);
            };
            gains.insert(
                img_info.id.to_string(),
                json!([
                    gain.gain_rgb[0] as f64,
                    gain.gain_rgb[1] as f64,
                    gain.gain_rgb[2] as f64,
                ]),
            );
        }

        let mut case = json!({
            "case": name,
            "projection": projection_id(projection),
            "lens": lens_kind,
            "project": project_rel,
            "engine": format!("engine/{name}.png"),
            "engineWarpedRef": format!("engine/{name}-solo0.png"),
            "width": OUT_W,
            "height": OUT_H,
            "modes": ["warped", "blended"],
            "meanRgb": { "blended": mean_full, "warpedRef": (mean_solo * 1000.0).round() / 1000.0 },
            "gains": gains,
        });
        if clipped {
            let images: Vec<String> = (0..YAW_DEG.len()).map(overexposed_file_name).collect();
            case["images"] = json!(images);
        }
        manifest_cases.push(case);

        files.insert(project_rel, project_json);
        files.insert(format!("engine/{name}.png"), res.preview_png);
        files.insert(format!("engine/{name}-solo0.png"), res_solo.preview_png);
    }

    let manifest = json!({
        "version": 1,
        "generator": "pe-frame-fixtures",
        "image_size": [IMG_W, IMG_H],
        "output_size": [OUT_W, OUT_H],
        "focal_px": FOCAL_PX,
        "yaw_deg": YAW_DEG,
        "note": "Generated by crates/aurastitch-tests/src/bin/pe_frame_fixtures.rs — do not edit by hand. Regenerate: cargo run -p aurastitch-tests --bin pe_frame_fixtures",
        "cases": manifest_cases,
    });
    files.insert(
        "manifest.json".to_string(),
        serde_json::to_vec_pretty(&manifest).context("serialize manifest")?,
    );

    Ok(files)
}

fn write_all(root: &Path, files: &BTreeMap<String, Vec<u8>>) -> Result<()> {
    for (rel, bytes) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("mkdir {}", parent.display()))?;
        }
        // Only rewrite changed files so `cargo run` stays a no-op diff when
        // nothing moved.
        if std::fs::read(&path).is_ok_and(|committed| committed == *bytes) {
            continue;
        }
        let mut f =
            std::fs::File::create(&path).with_context(|| format!("create {}", path.display()))?;
        f.write_all(bytes)
            .with_context(|| format!("write {}", path.display()))?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let root = fixtures_root();
    // Source images first: they are the render input the cases hash and load.
    let images_dir = root.join("images");
    std::fs::create_dir_all(&images_dir)
        .with_context(|| format!("mkdir {}", images_dir.display()))?;
    for (rel, bytes) in source_images()? {
        let path = root.join(rel);
        if !std::fs::read(&path).is_ok_and(|committed| committed == bytes) {
            std::fs::write(&path, bytes).with_context(|| format!("write {}", path.display()))?;
        }
    }
    let files = build_artifacts(&root)?;
    write_all(&root, &files)?;
    println!(
        "wrote {} fixture files under {}",
        files.len(),
        root.display()
    );
    Ok(())
}

#[cfg(test)]
#[path = "../json_diff.rs"]
mod json_diff;

/// Freshness gate: every committed fixture file must be what the generator +
/// the engine preview path produce today. Images must match byte for byte;
/// numbers in the JSON files may differ by rounding, because the last bits of
/// sin and cos in the camera poses depend on the platform. Runs in the
/// regular `cargo test -p aurastitch-tests` job — regenerate with
/// `cargo run -p aurastitch-tests --bin pe_frame_fixtures` after any engine
/// render change and commit the updated fixtures with the change.
#[cfg(test)]
mod tests {
    use super::*;

    fn matches(rel: &str, committed: &[u8], fresh: &[u8]) -> bool {
        if committed == fresh {
            return true;
        }
        let parse = |bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok();
        rel.ends_with(".json")
            && parse(committed)
                .zip(parse(fresh))
                .is_some_and(|(a, b)| json_diff::difference(&a, &b, "$").is_none())
    }

    #[test]
    fn pe_frame_fixtures_fresh() {
        let root = fixtures_root();
        let mut stale = Vec::new();
        let mut missing = Vec::new();
        // Source images first: build_artifacts() *reads* them (and folds their
        // content hashes into the project JSONs), so a tampered committed
        // source image would re-render self-consistently and slip past the
        // output comparison below. They are pure generator output.
        for (rel, expected) in source_images().expect("source images") {
            match std::fs::read(root.join(&rel)) {
                Ok(committed) => {
                    if committed != expected {
                        stale.push(rel);
                    }
                }
                Err(_) => missing.push(rel),
            }
        }
        let fresh = build_artifacts(&root).expect("fixtures rebuild");
        assert!(
            !fresh.is_empty(),
            "fixture build produced nothing — run `cargo run -p aurastitch-tests --bin pe_frame_fixtures`"
        );
        for (rel, bytes) in &fresh {
            match std::fs::read(root.join(rel)) {
                Ok(committed) => {
                    if !matches(rel, &committed, bytes) {
                        stale.push(rel.clone());
                    }
                }
                Err(_) => missing.push(rel.clone()),
            }
        }
        assert!(
            missing.is_empty() && stale.is_empty(),
            "gl-parity fixtures are stale or missing.\n  missing: {missing:?}\n  stale: {stale:?}\n\
             regenerate with `cargo run -p aurastitch-tests --bin pe_frame_fixtures` \
             and commit crates/aurastitch-tauri/e2e/__fixtures__/gl-parity/"
        );
    }
}
