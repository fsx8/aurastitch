//! Big-panorama stress harness (out-of-core render, memory
//! ceiling, disk budget, kill-and-resume equivalence).
//!
//! Renders a deterministic synthetic scene to a very large canvas through the
//! pipeline's tiled final-render path (`MemmapTiledOutput` + tile
//! checkpoints, `plan_memory_budget` with spill-to-disk preferred) and proves
//! three things:
//!
//! 1. **Bounded memory** — a sampler thread polls the render worker's RSS
//!    every `--sample-ms` (default 250 ms) and SIGKILLs the worker the moment
//!    peak RSS exceeds `--rss-ceiling-mb` (default 12 GiB). The harness never
//!    relies on the OOM killer; the ceiling is sampled and enforced.
//! 2. **Bounded disk** — before anything runs, the required scratch/output
//!    bytes (two full-canvas raw spills + scene + cache allowance) plus a
//!    safety margin are checked against the free space of the output volume;
//!    below that the harness refuses to start. Peak artifact bytes and the
//!    minimum observed free space are reported.
//! 3. **Resume equivalence** — the driver spawns the worker three times:
//!    an uninterrupted control render, an interrupted render that is
//!    SIGKILLed mid-render once its tile checkpoint reports at least
//!    `--kill-after-tiles` flushed tiles, and a resumed render that picks the
//!    checkpoint up. The resumed raw canvas must be byte-for-byte identical
//!    to the control raw canvas (the pipeline's own resume contract:
//!    per-tile rendering is deterministic and tile-local —
//!    `render_checkpoint::CheckpointingTiledOutput` flushes output bytes
//!    before persisting progress, so a killed worker loses at most the last
//!    unflushed tiles and the resume re-renders exactly those).
//!
//! Gating: both the driver and the worker refuse to run unless
//! `AURASTITCH_STRESS=1` is set, so the harness can never fire from a plain
//! `cargo test` / `cargo run` in CI. A future CI integration would add a
//! dedicated manual job that exports the variable (note for the
//! orchestrator; intentionally not wired here).
//!
//! Usage:
//!
//! ```text
//! AURASTITCH_STRESS=1 cargo run -p aurastitch-tests --bin big_pano_stress
//! AURASTITCH_STRESS=1 cargo run -p aurastitch-tests --release --bin big_pano_stress -- \
//!     --width 30000 --height 15000 --rss-ceiling-mb 12288
//! ```
//!
//! Scale-up knobs (defaults chosen so the run always completes on a modest
//! machine; see `--help` for the full list):
//! - `--width` / `--height`: output canvas. Defaults: 30000×15000 (450 MP,
//!   1.8 GiB raw RGBA8) in release builds, 6144×3072 in debug builds (a
//!   debug render of the full default canvas would take hours for no extra
//!   signal — the tile machinery, not the pixel count, is what is under
//!   test; the orchestrator may run one release-size pass).
//! - `--images` / `--img-w` / `--img-h`: synthetic source count/size.
//! - `--tile`: requested render tile size (the memory planner may shrink it).
//! - `--rss-ceiling-mb`: the FAIL threshold for peak worker RSS.
//! - `--disk-margin-mb`: free-disk safety margin refused below.
//! - `--kill-after-tiles`: checkpoint-flush threshold that triggers the
//!   SIGKILL (default: total tiles / 4, clamped to at least two flush
//!   batches).
//! - `--max-minutes`: wall-clock cap per worker run (default 120).
//! - `--out-dir`: scratch/output directory (default:
//!   `<tmp>/aurastitch-big-pano-stress`; ~2 canvas raws are left there next
//!   to `stress_report.json`, delete between runs).
//!
//! The structured JSON report is written to `<out-dir>/stress_report.json`
//! (canvas, tiles, peak RSS + when, peak disk, wall time, resume result).

use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as StdCommand, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context as _, Result};
use aurastitch_core::ba_backend::BaBackend;
use aurastitch_core::lens::{
    bearing_from_pixel_fisheye, FisheyeCircleParams, FisheyeFormat, LensParams,
};
use aurastitch_core::render::{
    plan_memory_budget, MemmapTiledOutput, MemoryBudgetRequest, RenderPixelLayout, TiledOutput,
    TiledOutputError, TiledOutputFlush,
};
use aurastitch_core::types::{CameraPose, Projection};
use aurastitch_pipeline::render_checkpoint::{
    checkpoint_path_for_raw, load_checkpoint, CheckpointingTiledOutput, RenderCheckpointV1,
};
use aurastitch_pipeline::Pipeline;
use aurastitch_project::{
    build_camera_solution, compute_image_hash_v2, fixture_project, AuraProjectV1, ImageRef,
    ProjectImageV1, HASH_ALGORITHM_FULL_V2,
};
use clap::{Parser, Subcommand};
use serde::Serialize;

const GATE_ENV: &str = "AURASTITCH_STRESS";
const JOB_KIND: &str = "big_pano_stress_rgba8_v1";
const FISHEYE_FOV_DEG: f64 = 180.0;
/// Fixed cache-space allowance baked into the disk preflight (the pipeline
/// cache under `<run-dir>/cache/<phase>` holds content-addressed stage
/// artifacts; for the neutral scene this is far more than needed).
const CACHE_ALLOWANCE_BYTES: u64 = 512 * 1024 * 1024;
/// Streaming chunk used for the byte-equivalence comparison and digests.
const COMPARE_CHUNK_BYTES: usize = 8 * 1024 * 1024;
/// Max RSS samples kept in the JSON report (downsampled by striding).
const REPORT_MAX_SAMPLES: usize = 512;

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

#[derive(Parser)]
#[command(
    name = "big_pano_stress",
    about = "Big-panorama stress harness (gated behind AURASTITCH_STRESS=1)"
)]
struct Cli {
    /// Driver options (default mode when no subcommand is given).
    #[command(flatten)]
    driver: DriverArgs,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Internal render worker spawned (and killed) by the driver.
    Worker(WorkerArgs),
}

/// Scene/render configuration shared by driver and worker; the worker receives
/// it as explicit flags so both sides can never disagree.
#[derive(Debug, Clone)]
struct SceneConfig {
    out_w: u32,
    out_h: u32,
    images: u32,
    img_w: u32,
    img_h: u32,
    requested_tile: u32,
}

#[derive(clap::Args, Debug)]
struct DriverArgs {
    /// Output/scratch directory for the run (report lands here too).
    #[arg(long)]
    out_dir: Option<PathBuf>,
    /// Output canvas width (release default 30000, debug default 6144).
    #[arg(long)]
    width: Option<u32>,
    /// Output canvas height (release default 15000, debug default 3072).
    #[arg(long)]
    height: Option<u32>,
    /// Number of synthetic source images (fisheye ring covering the sphere).
    #[arg(long, default_value_t = 5)]
    images: u32,
    /// Synthetic source image width.
    #[arg(long, default_value_t = 1024)]
    img_w: u32,
    /// Synthetic source image height.
    #[arg(long, default_value_t = 512)]
    img_h: u32,
    /// Requested render tile size (the memory planner may shrink it).
    #[arg(long, default_value_t = 512)]
    tile: u32,
    /// Peak-RSS ceiling (MiB); the worker is SIGKILLed the moment the sampler
    /// observes more. The run fails if that happens.
    #[arg(long, default_value_t = 12 * 1024)]
    rss_ceiling_mb: u64,
    /// Free-disk safety margin (MiB) refused below during preflight.
    #[arg(long, default_value_t = 2 * 1024)]
    disk_margin_mb: u64,
    /// RSS sampling interval (ms).
    #[arg(long, default_value_t = 250)]
    sample_ms: u64,
    /// Tiles per checkpoint flush (also the progress-line cadence).
    #[arg(long, default_value_t = 8)]
    flush_every: u32,
    /// Kill the interrupted worker once its checkpoint reports at least this
    /// many flushed tiles (default: total tiles / 4, min two flush batches).
    #[arg(long)]
    kill_after_tiles: Option<u64>,
    /// Wall-clock cap per worker run (minutes).
    #[arg(long, default_value_t = 120)]
    max_minutes: u64,
}

#[derive(clap::Args, Debug)]
struct WorkerArgs {
    #[arg(long)]
    run_dir: PathBuf,
    #[arg(long)]
    width: u32,
    #[arg(long)]
    height: u32,
    #[arg(long, default_value_t = 5)]
    images: u32,
    #[arg(long, default_value_t = 1024)]
    img_w: u32,
    #[arg(long, default_value_t = 512)]
    img_h: u32,
    #[arg(long, default_value_t = 512)]
    tile: u32,
    /// RSS ceiling (MiB) used as the memory-planner cap (the driver enforces
    /// the sampled kill; the worker only refuses plans that cannot fit).
    #[arg(long, default_value_t = 12 * 1024)]
    rss_ceiling_mb: u64,
    #[arg(long, default_value_t = 8)]
    flush_every: u32,
    /// Which output this worker drives: `control` (fresh uninterrupted raw)
    /// or `stress` (the interrupted-then-resumed raw).
    #[arg(long)]
    phase: String,
    /// Resume `stress` from its existing checkpoint instead of starting over.
    #[arg(long)]
    resume: bool,
    /// Cache subdirectory tag (fresh per driver-phase on purpose: the resumed
    /// run must recompute every stage, not reuse the killed run's cache).
    #[arg(long)]
    cache_tag: String,
}

fn default_canvas() -> (u32, u32) {
    // Debug builds render the reduced default (documented in the module docs;
    // an unoptimized render of the full canvas would take hours for no extra
    // signal — the tile machinery, not the pixel count, is what is under
    // test); release defaults to the full 30000x15000 (450 MP) mission canvas.
    if cfg!(debug_assertions) {
        (4096, 2048)
    } else {
        (30000, 15000)
    }
}

fn default_out_dir() -> PathBuf {
    std::env::temp_dir().join("aurastitch-big-pano-stress")
}

// ---------------------------------------------------------------------------
// Entry
// ---------------------------------------------------------------------------

fn main() {
    let code = match real_main() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("big_pano_stress: error: {err:#}");
            2
        }
    };
    std::process::exit(code);
}

fn real_main() -> Result<i32> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        // stderr: the worker's stdout is the kill-threshold protocol pipe.
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Worker(args)) => {
            gate("worker")?;
            run_worker(&args)?;
            Ok(0)
        }
        None => {
            gate("driver")?;
            run_driver(&cli.driver)
        }
    }
}

fn gate(role: &str) -> Result<()> {
    let enabled = matches!(std::env::var(GATE_ENV).as_deref(), Ok(v) if v != "0" && !v.is_empty());
    if !enabled {
        bail!(
            "{role} is gated behind {GATE_ENV}=1 (resource-stress harness; never run in CI by accident). \
             Export {GATE_ENV}=1 to run it."
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Deterministic synthetic scene
// ---------------------------------------------------------------------------

/// Deterministic integer-lattice hash in [0, 1).
fn hash2(ix: i64, iy: i64, salt: u64) -> f64 {
    let mut h = (ix as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (iy as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ salt.wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    ((h >> 11) as f64) / ((1u64 << 53) as f64)
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise whose x lattice wraps modulo `cols`, so the texture is
/// seamless in longitude around the sphere.
fn periodic_value_noise(u: f64, v: f64, cols: i64, salt: u64) -> f64 {
    let fx = u.floor();
    let fy = v.floor();
    let tx = smooth(u - fx);
    let ty = smooth(v - fy);
    let x0 = (fx as i64).rem_euclid(cols);
    let y0 = fy as i64;
    let wrap = |x: i64| x.rem_euclid(cols);
    let a = hash2(wrap(x0), y0, salt);
    let b = hash2(wrap(x0 + 1), y0, salt);
    let c = hash2(wrap(x0), y0 + 1, salt);
    let d = hash2(wrap(x0 + 1), y0 + 1, salt);
    a + (b - a) * tx + (c - a) * ty + (a - b - c + d) * tx * ty
}

/// World shade in [0, 1] for a unit direction (rotation-only rig: the scene
/// is a function of direction, so overlapping fisheye shots agree exactly).
fn world_shade(dir: [f64; 3]) -> f64 {
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2])
        .sqrt()
        .max(1e-12);
    let dx = dir[0] / len;
    let dy = dir[1] / len;
    let dz = dir[2] / len;
    let lat = dy.clamp(-1.0, 1.0).asin();
    let lon = dz.atan2(dx);
    const LON_COLS: i64 = 64;
    // u wraps seamlessly around the full turn; v spans the lat range once.
    let u = (lon / std::f64::consts::TAU).rem_euclid(1.0) * LON_COLS as f64;
    let v = (lat / std::f64::consts::FRAC_PI_2 + 1.0) * 12.0;
    let bands = (6.0 * lat).sin() * (8.0 * lon).cos();
    let fine = periodic_value_noise(u * 4.0, v * 4.0, LON_COLS * 4, 11);
    let coarse = periodic_value_noise(u / 4.0, v / 4.0, LON_COLS / 4, 23);
    (0.42
        + 0.16 * bands
        + 0.22 * fine
        + 0.14 * coarse
        + 0.06 * hash2(lon as i64, (lat * 100.0) as i64, 7))
    .clamp(0.0, 1.0)
}

fn per_pixel_grain(px: u32, py: u32) -> f64 {
    (hash2(px as i64, py as i64, 9) - 0.5) * 0.05
}

const TINTS: [[f64; 3]; 5] = [
    [1.0, 0.86, 0.78],
    [0.82, 1.0, 0.84],
    [0.78, 0.88, 1.0],
    [1.0, 0.96, 0.72],
    [0.88, 0.78, 1.0],
];

fn ring_yaw_deg(index: u32, count: u32) -> f64 {
    // Full 360-degree ring so the 180-degree fisheye shots cover the sphere.
    -180.0 + 360.0 * (f64::from(index) + 0.5) / f64::from(count)
}

/// Render one synthetic fisheye source through the engine's own camera model
/// (same conventions as `synthetic_photo::render_shot`: equidistant bearing
/// in CV y-down, negated y at the ADR-0011 y-up boundary, yaw about Y).
fn render_source_image(cfg: &SceneConfig, index: u32) -> image::RgbImage {
    let lens = LensParams::from_fisheye_circle(
        cfg.img_w,
        cfg.img_h,
        FisheyeCircleParams {
            format: FisheyeFormat::Circular,
            fov_deg: FISHEYE_FOV_DEG,
            fisheye_factor: 0.0,
        },
    );
    let yaw = ring_yaw_deg(index, cfg.images).to_radians();
    let (sy, cy) = yaw.sin_cos();
    // world = R * local, yaw about Y (pitch/roll zero).
    let r = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let tint = TINTS[index as usize % TINTS.len()];
    let mut img = image::RgbImage::new(cfg.img_w, cfg.img_h);
    for py in 0..cfg.img_h {
        for px in 0..cfg.img_w {
            let Some(bearing) =
                bearing_from_pixel_fisheye(&lens, f64::from(px) + 0.5, f64::from(py) + 0.5)
            else {
                // Outside the image circle: must contribute nothing on the
                // canvas (the renderer's coverage cull is the authority).
                img.put_pixel(px, py, image::Rgb([13, 13, 13]));
                continue;
            };
            let local = [bearing.x, -bearing.y, bearing.z];
            let world = [
                r[0][0] * local[0] + r[0][1] * local[1] + r[0][2] * local[2],
                r[1][0] * local[0] + r[1][1] * local[1] + r[1][2] * local[2],
                r[2][0] * local[0] + r[2][1] * local[1] + r[2][2] * local[2],
            ];
            let v = ((world_shade(world) + per_pixel_grain(px, py)) * 255.0)
                .round()
                .clamp(0.0, 255.0);
            img.put_pixel(
                px,
                py,
                image::Rgb([
                    (v * tint[0]).round().clamp(0.0, 255.0) as u8,
                    (v * tint[1]).round().clamp(0.0, 255.0) as u8,
                    (v * tint[2]).round().clamp(0.0, 255.0) as u8,
                ]),
            );
        }
    }
    img
}

fn encode_png(img: &image::RgbImage) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(std::io::Cursor::new(&mut bytes));
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgb8,
    )
    .context("encode synthetic source")?;
    Ok(bytes)
}

struct SceneInfo {
    source_bytes: u64,
}

/// Build the deterministic scene (idempotent: pure function of the config).
fn build_scene(run_dir: &Path, cfg: &SceneConfig) -> Result<SceneInfo> {
    let images_dir = run_dir.join("scene").join("images");
    std::fs::create_dir_all(&images_dir).context("create scene images dir")?;

    let mut project_images = Vec::new();
    let mut source_bytes = 0u64;
    for index in 0..cfg.images {
        let rel = format!("images/src_{index}.png");
        let path = run_dir.join("scene").join(&rel);
        let png = encode_png(&render_source_image(cfg, index))?;
        source_bytes += png.len() as u64;
        std::fs::write(&path, &png).with_context(|| format!("write source {}", path.display()))?;
        // v2 full-content identity: the hand-built solution's
        // inputs hash must survive the pipeline's hash refresh unchanged.
        let hash = compute_image_hash_v2(&path)
            .with_context(|| format!("hash source {}", path.display()))?;
        project_images.push(ProjectImageV1 {
            id: index,
            image: ImageRef {
                path: PathBuf::from(&rel),
                content_hash: Some(hash),
                hash_algorithm: HASH_ALGORITHM_FULL_V2.to_string(),
                hash_mtime: None,
                hash_size: None,
            },
            ..default_image_fields()
        });
    }

    let mut project = fixture_project(project_images);
    project.editor.projection = Projection::Spherical;
    project.editor.output_width = cfg.out_w;
    project.editor.output_height = cfg.out_h;
    // Neutral, fully deterministic photometric pipeline (mirrors the
    // pe_frame_fixtures blank project): pure warp + feather so per-tile
    // rendering depends only on (tile, inputs) — the resume-equivalence
    // precondition — while still exercising the tiled chunk scheduler.
    project.photometric.blend = "feather".to_string();
    project.photometric.feather_radius = 0;
    project.photometric.exposure_fusion = false;
    project.photometric.exposure_comp = "off".to_string();
    project.photometric.seam = "off".to_string();
    project.photometric.wb_kelvin = 6500;
    project.photometric.wb_tint = 0.0;

    // Hand-built pose ring persisted as a camera solution so every worker
    // invocation skips bundle adjustment and honors identical poses
    // (pe_frame_fixtures pattern; sentinel reprojection 0.0).
    let cameras: Vec<CameraPose> = (0..cfg.images)
        .map(|index| CameraPose {
            rotation: aurastitch_core::panorama::rotation_matrix_from_yaw_pitch_roll_deg(
                ring_yaw_deg(index, cfg.images),
                0.0,
                0.0,
            )
            .into(),
            focal_length_px: f64::from(cfg.img_w),
            lens: Some(LensParams::from_fisheye_circle(
                cfg.img_w,
                cfg.img_h,
                FisheyeCircleParams {
                    format: FisheyeFormat::Circular,
                    fov_deg: FISHEYE_FOV_DEG,
                    fisheye_factor: 0.0,
                },
            )),
            ca: None,
            translation: None,
        })
        .collect();
    project.camera_solution =
        build_camera_solution(&project, &cameras, "big-pano-stress:hand-built", 0.0);

    let project_path = run_dir.join("scene").join("stress.aurastitch.json");
    project
        .save_json(&project_path)
        .with_context(|| format!("save scene project {}", project_path.display()))?;
    Ok(SceneInfo { source_bytes })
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

// ---------------------------------------------------------------------------
// Memory plan (shared driver/worker; deterministic)
// ---------------------------------------------------------------------------

struct Plan {
    effective_tile: u32,
    spill_to_disk: bool,
    estimated_peak_bytes: u64,
    within_budget: bool,
}

fn plan_render(cfg: &SceneConfig, cap_bytes: u64) -> Plan {
    let decision = plan_memory_budget(MemoryBudgetRequest {
        threads: aurastitch_core::final_render_quality::default_render_threads() as u32,
        width: cfg.out_w,
        height: cfg.out_h,
        pixel_layout: RenderPixelLayout::Rgba8,
        requested_tile_size: cfg.requested_tile,
        min_tile_size: 16,
        scratch_tiles: 12,
        prefer_spill_to_disk: true,
        cap_bytes: Some(cap_bytes),
    });
    Plan {
        effective_tile: decision.effective_tile_size,
        spill_to_disk: decision.spill_to_disk,
        estimated_peak_bytes: decision.estimated_peak_bytes,
        within_budget: decision.within_budget,
    }
}

fn tiles_for(out_w: u32, out_h: u32, tile: u32) -> (u32, u32, u64) {
    let t = tile.max(1);
    let tx = out_w.div_ceil(t).max(1);
    let ty = out_h.div_ceil(t).max(1);
    (tx, ty, u64::from(tx) * u64::from(ty))
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

fn run_worker(args: &WorkerArgs) -> Result<()> {
    if args.phase != "control" && args.phase != "stress" {
        bail!(
            "--phase must be 'control' or 'stress', got {:?}",
            args.phase
        );
    }
    if args.resume && args.phase != "stress" {
        bail!("--resume only applies to the stress phase");
    }
    let cfg = SceneConfig {
        out_w: args.width,
        out_h: args.height,
        images: args.images,
        img_w: args.img_w,
        img_h: args.img_h,
        requested_tile: args.tile,
    };
    let project_path = args.run_dir.join("scene").join("stress.aurastitch.json");
    if !project_path.is_file() {
        bail!(
            "scene project {} missing; run the driver first (it builds the scene)",
            project_path.display()
        );
    }
    let project = AuraProjectV1::load_json(&project_path)
        .with_context(|| format!("load scene project {}", project_path.display()))?;
    let (proj_w, proj_h) = project.editor.output_size();
    if (proj_w, proj_h) != (cfg.out_w, cfg.out_h) {
        bail!(
            "scene canvas {}x{} disagrees with --width/--height {}x{}",
            proj_w,
            proj_h,
            cfg.out_w,
            cfg.out_h
        );
    }

    let cap_bytes = args
        .rss_ceiling_mb
        .saturating_mul(1024)
        .saturating_mul(1024);
    let plan = plan_render(&cfg, cap_bytes);
    if !plan.within_budget {
        bail!(
            "memory plan cannot fit the ceiling: cap={cap_bytes} estimated_peak={} min_tile={}",
            plan.estimated_peak_bytes,
            plan.effective_tile
        );
    }
    let tile = plan.effective_tile;
    let (tiles_x, tiles_y, tiles_total) = tiles_for(cfg.out_w, cfg.out_h, tile);
    println!(
        "STRESS_PLAN tile={tile} spill={} est_peak={} tiles={tiles_x}x{tiles_y}",
        plan.spill_to_disk, plan.estimated_peak_bytes
    );

    let cache_dir = args.run_dir.join("cache").join(&args.cache_tag);
    // The cache store canonicalizes its parent; it must exist up front.
    std::fs::create_dir_all(&cache_dir)
        .with_context(|| format!("create cache dir {}", cache_dir.display()))?;
    let mut pipeline = Pipeline::new(cache_dir);
    pipeline.set_gpu_enabled(false);
    pipeline.set_metrics_enabled(false);
    pipeline.set_final_render_tile_size(tile);

    let raw_path = args.run_dir.join(format!("{}.rgba8.raw", args.phase));
    let ckpt_path = checkpoint_path_for_raw(&raw_path);
    let project_bytes = std::fs::read(&project_path)?;
    let job_key = format!(
        "{JOB_KIND}:{:016x}",
        fnv1a64_chain(&[
            project_bytes.as_slice(),
            &cfg.out_w.to_le_bytes(),
            &cfg.out_h.to_le_bytes(),
            &tile.to_le_bytes(),
        ])
    );

    let resume = args.resume;
    let mut ckpt = if resume {
        let existing = load_checkpoint(&ckpt_path)
            .with_context(|| format!("load checkpoint {}", ckpt_path.display()))?
            .ok_or_else(|| {
                anyhow::anyhow!("no checkpoint at {} to resume from", ckpt_path.display())
            })?;
        if existing.job_key != job_key
            || existing.out_w != cfg.out_w
            || existing.out_h != cfg.out_h
            || existing.tile_size != tile
        {
            bail!(
                "checkpoint {} is incompatible (job_key/dims/tile changed); refusing to resume",
                ckpt_path.display()
            );
        }
        if !raw_path.is_file() {
            bail!(
                "checkpoint exists but raw output {} is missing",
                raw_path.display()
            );
        }
        existing
    } else {
        let _ = std::fs::remove_file(&raw_path);
        let _ = std::fs::remove_file(&ckpt_path);
        RenderCheckpointV1::new(job_key, cfg.out_w, cfg.out_h, tile)
    };
    ckpt.normalize();
    ckpt.validate_basic()?;

    let mut memmap = if resume {
        MemmapTiledOutput::new_resumable(raw_path.clone())
    } else {
        MemmapTiledOutput::new(raw_path.clone())
    };
    let mut ckpt_out = CheckpointingTiledOutput::new(
        &mut memmap,
        ckpt_path.clone(),
        ckpt,
        // Auto-flush disabled: the progress wrapper drives flushing so the
        // checkpoint cadence and the stdout progress lines stay in lockstep.
        u32::MAX,
    );
    let done_before = ckpt_out.completed_set().len() as u64;
    let done: BTreeSet<u32> = ckpt_out.completed_set().iter().copied().collect();
    let tiles_x = ckpt_out.checkpoint().tiles_x();
    let tile_filter = move |x: u32, y: u32, _tw: u32, _th: u32| {
        let tx = x / tile.max(1);
        let ty = y / tile.max(1);
        let idx = ty.saturating_mul(tiles_x).saturating_add(tx);
        !done.contains(&idx)
    };

    let mut progress = ProgressTiledOutput {
        inner: &mut ckpt_out,
        flush_every: args.flush_every.max(1),
        written: 0,
        done_before,
        tiles_total,
    };
    let _ = pipeline.render_final_to_output_filtered(
        &project_path,
        &project,
        BaBackend::InProcess,
        &mut progress,
        tile_filter,
    )?;
    progress.finish()?;
    // `progress` borrows `ckpt_out` mutably; its last use above ends the
    // borrow (NLL) so the final flush below can take it again.
    ckpt_out.flush()?;
    let raw_len = std::fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
    println!("STRESS_DONE {raw_len}");
    std::io::stdout().flush().ok();
    Ok(())
}

/// Thin `TiledOutput` wrapper that keeps the tile checkpoint and the stdout
/// progress protocol in lockstep: every `flush_every` tiles it flushes the
/// checkpoint (msync + atomic progress write, the pipeline's crash-safe
/// ordering) and reports the flushed count to the driver on stdout.
struct ProgressTiledOutput<'a, 'b, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    inner: &'a mut CheckpointingTiledOutput<'b, I>,
    flush_every: u32,
    written: u64,
    done_before: u64,
    tiles_total: u64,
}

impl<'a, 'b, I> ProgressTiledOutput<'a, 'b, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    fn flush_progress(&mut self) -> Result<(), TiledOutputError> {
        self.inner
            .flush()
            .map_err(|e| TiledOutputError::InvalidInput {
                message: format!("checkpoint flush failed: {e:#}"),
            })?;
        println!(
            "STRESS_FLUSH {} {}",
            self.done_before + self.written,
            self.tiles_total
        );
        std::io::stdout().flush().ok();
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        if self.written == 0 || !self.written.is_multiple_of(u64::from(self.flush_every)) {
            self.flush_progress()?;
        }
        Ok(())
    }
}

impl<'a, 'b, I> TiledOutput for ProgressTiledOutput<'a, 'b, I>
where
    I: TiledOutput + TiledOutputFlush,
{
    fn init(&mut self, width: u32, height: u32) -> Result<(), TiledOutputError> {
        self.inner.init(width, height)
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        self.inner.dimensions()
    }

    fn write_tile_rgba8(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<(), TiledOutputError> {
        self.inner.write_tile_rgba8(x, y, w, h, rgba)?;
        self.written += 1;
        if self.written.is_multiple_of(u64::from(self.flush_every)) {
            self.flush_progress()?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Process monitoring: RSS sampling, ceiling enforcement, kill, disk watch
// ---------------------------------------------------------------------------

fn rss_sampling_supported() -> bool {
    cfg!(unix)
}

/// Resident set size of `pid` in bytes, or None if it cannot be read
/// (process gone, permission denied, unsupported platform).
fn sample_rss_bytes(pid: u32) -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let ret = unsafe {
            libc::proc_pidinfo(
                pid as libc::pid_t,
                libc::PROC_PIDTASKINFO,
                0,
                &mut info as *mut libc::proc_taskinfo as *mut libc::c_void,
                std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int,
            )
        };
        if ret <= 0 {
            None
        } else {
            Some(info.pti_resident_size)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
        let rss_pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(0) as u64;
        Some(rss_pages.saturating_mul(page))
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "linux")))]
    {
        let out = StdCommand::new("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let kb: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kb.saturating_mul(1024))
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

fn free_disk_bytes(path: &Path) -> Result<u64> {
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())
            .context("path for statvfs")?;
        let mut fs: libc::statvfs = unsafe { std::mem::zeroed() };
        let ret = unsafe { libc::statvfs(c.as_ptr(), &mut fs) };
        if ret != 0 {
            bail!("statvfs failed for {}", path.display());
        }
        // Same conversion pattern as the pipeline's preflight (statvfs fields
        // are C typedefs whose width differs across unix platforms).
        let bsize = fs.f_frsize as u64;
        let bavail = fs.f_bavail as u64;
        Ok(bsize.saturating_mul(bavail))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        bail!("free-disk preflight requires a unix statvfs(2); unsupported on this platform")
    }
}

/// Total size of regular files under `dir` (symlinks skipped, bounded depth).
fn dir_size_bytes(dir: &Path) -> u64 {
    const MAX_DEPTH: usize = 16;
    fn walk(dir: &Path, depth: usize, out: &mut u64) {
        if depth > MAX_DEPTH {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                walk(&entry.path(), depth + 1, out);
            } else if let Ok(md) = entry.metadata() {
                *out = out.saturating_add(md.len());
            }
        }
    }
    let mut total = 0u64;
    walk(dir, 0, &mut total);
    total
}

#[derive(Debug, Serialize)]
struct RunOutcome {
    phase: String,
    exit_code: Option<i32>,
    killed_by_driver: bool,
    kill_reason: Option<String>,
    wall_ms: u64,
    peak_rss_bytes: u64,
    peak_rss_at_ms: u64,
    sample_count: usize,
    flushed_tiles_max: u64,
    #[serde(skip_serializing)]
    samples: Vec<(u64, u64)>,
}

impl RunOutcome {
    fn success(&self) -> bool {
        !self.killed_by_driver && self.exit_code == Some(0)
    }
}

fn downsample(samples: &[(u64, u64)]) -> Vec<[u64; 2]> {
    if samples.len() <= REPORT_MAX_SAMPLES {
        return samples.iter().map(|(t, r)| [*t, *r]).collect();
    }
    let stride = samples.len().div_ceil(REPORT_MAX_SAMPLES);
    samples
        .iter()
        .step_by(stride)
        .map(|(t, r)| [*t, *r])
        .collect()
}

struct DiskWatch {
    watch_dir: PathBuf,
    free_dir: PathBuf,
    peak_artifacts_bytes: u64,
    min_free_bytes: u64,
}

impl DiskWatch {
    fn new(watch_dir: PathBuf, free_dir: PathBuf, free_before: u64) -> Self {
        Self {
            watch_dir,
            free_dir,
            peak_artifacts_bytes: 0,
            min_free_bytes: free_before,
        }
    }

    fn observe(&mut self) {
        self.peak_artifacts_bytes = self
            .peak_artifacts_bytes
            .max(dir_size_bytes(&self.watch_dir));
        if let Ok(free) = free_disk_bytes(&self.free_dir) {
            self.min_free_bytes = self.min_free_bytes.min(free);
        }
    }
}

struct SpawnSpec {
    phase: &'static str,
    cache_tag: &'static str,
    resume: bool,
}

/// Run one worker under the sampler: poll RSS every `sample_ms`, enforce the
/// ceiling with an immediate SIGKILL, relay the stdout progress protocol,
/// optionally kill once the checkpoint reports `kill_after` flushed tiles,
/// and cap the wall clock. All kills are SIGKILLs (mission spec).
#[allow(clippy::too_many_arguments)]
fn monitored_run(
    exe: &Path,
    run_dir: &Path,
    cfg: &SceneConfig,
    spec: SpawnSpec,
    ceiling_bytes: u64,
    sample_ms: u64,
    flush_every: u32,
    kill_after: Option<u64>,
    max_minutes: u64,
    disk: &mut DiskWatch,
) -> Result<RunOutcome> {
    let mut args = vec![
        "--run-dir".to_string(),
        run_dir.display().to_string(),
        "--width".to_string(),
        cfg.out_w.to_string(),
        "--height".to_string(),
        cfg.out_h.to_string(),
        "--images".to_string(),
        cfg.images.to_string(),
        "--img-w".to_string(),
        cfg.img_w.to_string(),
        "--img-h".to_string(),
        cfg.img_h.to_string(),
        "--tile".to_string(),
        cfg.requested_tile.to_string(),
        "--rss-ceiling-mb".to_string(),
        (ceiling_bytes / (1024 * 1024)).to_string(),
        "--flush-every".to_string(),
        flush_every.to_string(),
        "--phase".to_string(),
        spec.phase.to_string(),
        "--cache-tag".to_string(),
        spec.cache_tag.to_string(),
    ];
    if spec.resume {
        args.push("--resume".to_string());
    }

    let mut child = StdCommand::new(exe)
        .arg("worker")
        .args(&args)
        .env(GATE_ENV, "1")
        .current_dir(run_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("spawn worker phase {}", spec.phase))?;
    let pid = child.id();
    let started = Instant::now();
    let queue: Arc<Mutex<VecDeque<String>>> = Arc::default();
    let reader = {
        let mut stdout = child.stdout.take().context("worker stdout piped")?;
        let queue = Arc::clone(&queue);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(&mut stdout);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line) {
                if n == 0 {
                    break;
                }
                if let Ok(mut q) = queue.lock() {
                    q.push_back(std::mem::take(&mut line));
                }
                line = String::new();
            }
        })
    };

    let mut outcome = RunOutcome {
        phase: spec.phase.to_string(),
        exit_code: None,
        killed_by_driver: false,
        kill_reason: None,
        wall_ms: 0,
        peak_rss_bytes: 0,
        peak_rss_at_ms: 0,
        sample_count: 0,
        flushed_tiles_max: 0,
        samples: Vec::new(),
    };
    let poll = Duration::from_millis(sample_ms.max(10));
    let wall_cap = Duration::from_secs(max_minutes.saturating_mul(60));
    let kill = |child: &mut Child, outcome: &mut RunOutcome, reason: &str| {
        outcome.killed_by_driver = true;
        outcome.kill_reason = Some(reason.to_string());
        // SIGKILL via std (unix impl sends SIGKILL); ignore "already exited".
        let _ = child.kill();
    };

    loop {
        std::thread::sleep(poll);
        let elapsed_ms = started.elapsed().as_millis() as u64;
        if let Some(status) = child.try_wait()? {
            outcome.exit_code = status.code();
            break;
        }
        if let Some(rss) = sample_rss_bytes(pid) {
            outcome.sample_count += 1;
            outcome.samples.push((elapsed_ms, rss));
            if rss > outcome.peak_rss_bytes {
                outcome.peak_rss_bytes = rss;
                outcome.peak_rss_at_ms = elapsed_ms;
            }
            if rss > ceiling_bytes {
                kill(
                    &mut child,
                    &mut outcome,
                    &format!("RSS ceiling exceeded: sampled {rss} > cap {ceiling_bytes}"),
                );
                break;
            }
        }
        // Drain the worker's stdout progress protocol.
        let drained: Vec<String> = match queue.lock() {
            Ok(mut q) => q.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        for line in drained {
            if let Some(rest) = line.strip_prefix("STRESS_FLUSH ") {
                if let Some(done) = rest.split_whitespace().next().and_then(|v| v.parse().ok()) {
                    outcome.flushed_tiles_max = outcome.flushed_tiles_max.max(done);
                    if let Some(ka) = kill_after {
                        if done >= ka {
                            kill(
                                &mut child,
                                &mut outcome,
                                &format!("kill threshold reached: {done} flushed tiles >= {ka}"),
                            );
                        }
                    }
                }
            }
        }
        if outcome.killed_by_driver {
            break;
        }
        if elapsed_ms % 4 <= 1 {
            disk.observe();
        }
        if started.elapsed() > wall_cap {
            kill(&mut child, &mut outcome, "wall-clock cap exceeded");
            break;
        }
    }

    if outcome.killed_by_driver {
        let _ = child.kill();
    }
    let status = child.wait()?;
    if outcome.exit_code.is_none() {
        outcome.exit_code = status.code();
    }
    let _ = reader.join();
    // Final drain (progress lines racing the kill) and final disk sample.
    if let Ok(mut q) = queue.lock() {
        for line in q.drain(..) {
            if let Some(rest) = line.strip_prefix("STRESS_FLUSH ") {
                if let Some(done) = rest.split_whitespace().next().and_then(|v| v.parse().ok()) {
                    outcome.flushed_tiles_max = outcome.flushed_tiles_max.max(done);
                }
            }
        }
    }
    outcome.wall_ms = started.elapsed().as_millis() as u64;
    disk.observe();
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Driver
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct StressReport {
    version: u32,
    harness: &'static str,
    started_unix_ms: u64,
    wall_ms: u64,
    build_profile: &'static str,
    canvas: CanvasReport,
    scene: SceneReport,
    plan: PlanReport,
    disk: DiskReport,
    runs: Vec<RunReport>,
    resume: ResumeReport,
    result: ResultReport,
}

#[derive(Serialize)]
struct CanvasReport {
    width: u32,
    height: u32,
    megapixels: f64,
    raw_rgba8_bytes: u64,
}

#[derive(Serialize)]
struct SceneReport {
    images: u32,
    img_width: u32,
    img_height: u32,
    source_bytes: u64,
    projection: &'static str,
    lens: String,
}

#[derive(Serialize)]
struct PlanReport {
    requested_tile: u32,
    effective_tile: u32,
    tiles_x: u32,
    tiles_y: u32,
    tiles_total: u64,
    spill_to_disk: bool,
    estimated_peak_bytes: u64,
    rss_ceiling_bytes: u64,
    within_budget: bool,
}

#[derive(Serialize)]
struct DiskReport {
    free_before_bytes: u64,
    required_bytes: u64,
    safety_margin_bytes: u64,
    peak_artifacts_bytes: u64,
    min_free_observed_bytes: u64,
    preflight_ok: bool,
    below_margin_during_run: bool,
}

#[derive(Serialize)]
struct RunReport {
    phase: String,
    wall_ms: u64,
    exit_code: Option<i32>,
    killed_by_driver: bool,
    kill_reason: Option<String>,
    peak_rss_bytes: u64,
    peak_rss_at_ms: u64,
    sample_count: usize,
    flushed_tiles_max: u64,
    samples_downsampled: Vec<[u64; 2]>,
}

#[derive(Serialize)]
struct ResumeReport {
    kill_after_tiles: u64,
    killed_mid_render: bool,
    checkpoint_tiles_at_kill: u64,
    resumed_completed_tiles: u64,
    control_raw_bytes: u64,
    resumed_raw_bytes: u64,
    byte_identical: bool,
    control_fnv1a64: String,
    resumed_fnv1a64: String,
}

#[derive(Serialize)]
struct ResultReport {
    pass: bool,
    failures: Vec<String>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn run_driver(d: &DriverArgs) -> Result<i32> {
    let started_unix_ms = now_unix_ms();
    let t_total = Instant::now();

    if !rss_sampling_supported() {
        bail!("no RSS sampler for this platform; the harness refuses to run without enforced ceilings");
    }
    let (def_w, def_h) = default_canvas();
    let cfg = SceneConfig {
        out_w: d.width.unwrap_or(def_w),
        out_h: d.height.unwrap_or(def_h),
        images: d.images.max(1),
        img_w: d.img_w,
        img_h: d.img_h,
        requested_tile: d.tile,
    };
    if cfg.out_w == 0 || cfg.out_h == 0 || cfg.img_w < 32 || cfg.img_h < 32 {
        bail!("canvas and source dimensions must be positive (sources >= 32px)");
    }
    let run_dir = d.out_dir.clone().unwrap_or_else(default_out_dir);
    std::fs::create_dir_all(&run_dir)
        .with_context(|| format!("create out dir {}", run_dir.display()))?;
    // Workers run with cwd=run_dir and re-resolve --run-dir; absolute paths
    // keep a relative --out-dir from resolving against the wrong base.
    let run_dir = std::fs::canonicalize(&run_dir)
        .with_context(|| format!("canonicalize {}", run_dir.display()))?;

    let ceiling_bytes = d.rss_ceiling_mb.saturating_mul(1024).saturating_mul(1024);
    let margin_bytes = d.disk_margin_mb.saturating_mul(1024).saturating_mul(1024);
    let plan = plan_render(&cfg, ceiling_bytes);
    if !plan.within_budget {
        bail!(
            "memory plan cannot fit the RSS ceiling: cap={ceiling_bytes} estimated_peak={} min_tile={}",
            plan.estimated_peak_bytes,
            plan.effective_tile
        );
    }
    let tile = plan.effective_tile;
    let (tiles_x, tiles_y, tiles_total) = tiles_for(cfg.out_w, cfg.out_h, tile);
    let kill_after = d
        .kill_after_tiles
        .unwrap_or_else(|| (tiles_total / 4).clamp(u64::from(d.flush_every.max(1)) * 2, u64::MAX));

    // Disk preflight: two full-canvas raw spills (control + resumed), the
    // synthetic sources, a fixed cache allowance, and the safety margin.
    let raw_bytes = u64::from(cfg.out_w) * u64::from(cfg.out_h) * 4;
    let source_estimate =
        u64::from(cfg.images) * u64::from(cfg.img_w) * u64::from(cfg.img_h) * 3 * 2; // PNG overhead factor 2
    let required = raw_bytes
        .saturating_mul(2)
        .saturating_add(CACHE_ALLOWANCE_BYTES)
        .saturating_add(source_estimate);
    let free_before = free_disk_bytes(&run_dir)?;
    let preflight_ok = free_before.saturating_sub(margin_bytes) >= required;
    let mut failures: Vec<String> = Vec::new();
    if !preflight_ok {
        bail!(
            "disk preflight failed: free={} required={} (incl. {} MiB margin) on {}",
            free_before,
            required.saturating_add(margin_bytes),
            d.disk_margin_mb,
            run_dir.display()
        );
    }

    println!(
        "big_pano_stress: canvas {}x{} ({} MP, raw {} MiB), tile {tile}, tiles {tiles_x}x{tiles_y}={tiles_total}, \
         ceiling {} MiB, kill after {kill_after} flushed tiles",
        cfg.out_w,
        cfg.out_h,
        raw_bytes / 4_000_000,
        raw_bytes / (1024 * 1024),
        d.rss_ceiling_mb,
    );

    let scene = build_scene(&run_dir, &cfg)?;
    let scene_report = SceneReport {
        images: cfg.images,
        img_width: cfg.img_w,
        img_height: cfg.img_h,
        source_bytes: scene.source_bytes,
        projection: "spherical",
        lens: format!("equidistant fisheye {FISHEYE_FOV_DEG}deg circular"),
    };

    let mut disk = DiskWatch::new(run_dir.clone(), run_dir.clone(), free_before);
    let exe = std::env::current_exe().context("current_exe")?;

    // Phase 1: uninterrupted control render.
    let control = monitored_run(
        &exe,
        &run_dir,
        &cfg,
        SpawnSpec {
            phase: "control",
            cache_tag: "control",
            resume: false,
        },
        ceiling_bytes,
        d.sample_ms,
        d.flush_every,
        None,
        d.max_minutes,
        &mut disk,
    )?;
    if !control.success() {
        failures.push(format!(
            "control render failed: exit={:?} killed={:?}",
            control.exit_code, control.kill_reason
        ));
    }
    let control_raw = run_dir.join("control.rgba8.raw");
    let control_len = std::fs::metadata(&control_raw)
        .map(|m| m.len())
        .unwrap_or(0);
    if control_len != raw_bytes {
        failures.push(format!(
            "control raw length {control_len} != expected canvas raw {raw_bytes}"
        ));
    }

    // Phase 2: interrupted render, SIGKILLed at the checkpoint threshold.
    let interrupted = monitored_run(
        &exe,
        &run_dir,
        &cfg,
        SpawnSpec {
            phase: "stress",
            cache_tag: "interrupted",
            resume: false,
        },
        ceiling_bytes,
        d.sample_ms,
        d.flush_every,
        Some(kill_after),
        d.max_minutes,
        &mut disk,
    )?;
    let killed_mid_render = interrupted.killed_by_driver
        && interrupted.exit_code.is_none()
        && interrupted
            .kill_reason
            .as_deref()
            .is_some_and(|r| r.starts_with("kill threshold"));
    if !killed_mid_render {
        failures.push(format!(
            "interrupted run was not SIGKILLed mid-render at the checkpoint threshold \
             (exit={:?}, killed={}, reason={:?}); enlarge the canvas or lower --kill-after-tiles",
            interrupted.exit_code, interrupted.killed_by_driver, interrupted.kill_reason
        ));
    }
    let stress_raw = run_dir.join("stress.rgba8.raw");
    let stress_ckpt = checkpoint_path_for_raw(&stress_raw);
    let ckpt_at_kill = load_checkpoint(&stress_ckpt)?.map(|c| c.completed_tiles.len() as u64);
    if ckpt_at_kill.unwrap_or(0) == 0 {
        failures.push("checkpoint at kill time has no completed tiles".to_string());
    }
    if interrupted.peak_rss_bytes > ceiling_bytes {
        failures.push(format!(
            "interrupted run sampled RSS above ceiling: {} > {}",
            interrupted.peak_rss_bytes, ceiling_bytes
        ));
    }

    // Phase 3: resume from the checkpoint and finish the canvas.
    let resumed = monitored_run(
        &exe,
        &run_dir,
        &cfg,
        SpawnSpec {
            phase: "stress",
            cache_tag: "resume",
            resume: true,
        },
        ceiling_bytes,
        d.sample_ms,
        d.flush_every,
        None,
        d.max_minutes,
        &mut disk,
    )?;
    if !resumed.success() {
        failures.push(format!(
            "resume render failed: exit={:?} killed={:?}",
            resumed.exit_code, resumed.kill_reason
        ));
    }
    let resumed_done = load_checkpoint(&stress_ckpt)?
        .map(|c| c.completed_tiles.len() as u64)
        .unwrap_or(0);
    if resumed_done != tiles_total {
        failures.push(format!(
            "resumed checkpoint has {resumed_done}/{tiles_total} tiles; render incomplete"
        ));
    }
    if resumed.peak_rss_bytes > ceiling_bytes {
        failures.push(format!(
            "resumed run sampled RSS above ceiling: {} > {}",
            resumed.peak_rss_bytes, ceiling_bytes
        ));
    }

    // Resume equivalence: byte-for-byte against the uninterrupted control.
    let (byte_identical, len_a, len_b, dig_a, dig_b) =
        compare_files_streaming(&control_raw, &stress_raw)?;
    if !byte_identical {
        failures.push(format!(
            "resume equivalence FAILED: control len {len_a} vs resumed len {len_b}"
        ));
    }

    let below_margin = disk.min_free_bytes < margin_bytes;
    if below_margin {
        failures.push(format!(
            "free disk dipped below the safety margin during the run: min {} < margin {}",
            disk.min_free_bytes, margin_bytes
        ));
    }

    for (label, run) in [
        ("control", &control),
        ("interrupted", &interrupted),
        ("resume", &resumed),
    ] {
        if run.peak_rss_bytes == 0 {
            failures.push(format!("{label} run produced no RSS samples"));
        }
    }

    let pass = failures.is_empty();
    let report = StressReport {
        version: 1,
        harness: "big_pano_stress",
        started_unix_ms,
        wall_ms: t_total.elapsed().as_millis() as u64,
        build_profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        canvas: CanvasReport {
            width: cfg.out_w,
            height: cfg.out_h,
            megapixels: raw_bytes as f64 / 4.0 / 1_000_000.0,
            raw_rgba8_bytes: raw_bytes,
        },
        scene: scene_report,
        plan: PlanReport {
            requested_tile: cfg.requested_tile,
            effective_tile: tile,
            tiles_x,
            tiles_y,
            tiles_total,
            spill_to_disk: plan.spill_to_disk,
            estimated_peak_bytes: plan.estimated_peak_bytes,
            rss_ceiling_bytes: ceiling_bytes,
            within_budget: plan.within_budget,
        },
        disk: DiskReport {
            free_before_bytes: free_before,
            required_bytes: required,
            safety_margin_bytes: margin_bytes,
            peak_artifacts_bytes: disk.peak_artifacts_bytes,
            min_free_observed_bytes: disk.min_free_bytes,
            preflight_ok,
            below_margin_during_run: below_margin,
        },
        runs: vec![control, interrupted, resumed]
            .into_iter()
            .map(|o| {
                let samples_downsampled = downsample(&o.samples);
                RunReport {
                    phase: o.phase,
                    wall_ms: o.wall_ms,
                    exit_code: o.exit_code,
                    killed_by_driver: o.killed_by_driver,
                    kill_reason: o.kill_reason,
                    peak_rss_bytes: o.peak_rss_bytes,
                    peak_rss_at_ms: o.peak_rss_at_ms,
                    sample_count: o.sample_count,
                    flushed_tiles_max: o.flushed_tiles_max,
                    samples_downsampled,
                }
            })
            .collect(),
        resume: ResumeReport {
            kill_after_tiles: kill_after,
            killed_mid_render,
            checkpoint_tiles_at_kill: ckpt_at_kill.unwrap_or(0),
            resumed_completed_tiles: resumed_done,
            control_raw_bytes: len_a,
            resumed_raw_bytes: len_b,
            byte_identical,
            control_fnv1a64: format!("{dig_a:016x}"),
            resumed_fnv1a64: format!("{dig_b:016x}"),
        },
        result: ResultReport {
            pass,
            failures: failures.clone(),
        },
    };
    let report_path = run_dir.join("stress_report.json");
    std::fs::write(
        &report_path,
        serde_json::to_vec_pretty(&report).context("serialize report")?,
    )
    .with_context(|| format!("write report {}", report_path.display()))?;

    println!(
        "big_pano_stress: peak RSS control {:.0} MiB / interrupted {:.0} MiB / resume {:.0} MiB (ceiling {} MiB), \
         peak artifacts {:.0} MiB, min free {:.0} MiB",
        report.runs[0].peak_rss_bytes as f64 / (1024.0 * 1024.0),
        report.runs[1].peak_rss_bytes as f64 / (1024.0 * 1024.0),
        report.runs[2].peak_rss_bytes as f64 / (1024.0 * 1024.0),
        d.rss_ceiling_mb,
        disk.peak_artifacts_bytes as f64 / (1024.0 * 1024.0),
        disk.min_free_bytes as f64 / (1024.0 * 1024.0),
    );
    println!(
        "big_pano_stress: resume {} (kill at {} tiles, resumed {}/{tiles_total}, wall {:.1}s total)",
        if byte_identical { "byte-identical" } else { "MISMATCH" },
        ckpt_at_kill.unwrap_or(0),
        resumed_done,
        t_total.elapsed().as_secs_f64(),
    );
    println!("big_pano_stress: report at {}", report_path.display());
    if pass {
        println!("big_pano_stress: PASS");
        Ok(0)
    } else {
        for failure in &failures {
            println!("big_pano_stress: FAIL: {failure}");
        }
        Ok(1)
    }
}

// ---------------------------------------------------------------------------
// Small shared helpers
// ---------------------------------------------------------------------------

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// FNV-1a over several byte slices in order (no intermediate allocation).
fn fnv1a64_chain(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &b in *part {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

/// Stream both files in fixed chunks: byte comparison plus per-file FNV-1a
/// digests (never materializing either canvas in memory).
fn compare_files_streaming(a: &Path, b: &Path) -> Result<(bool, u64, u64, u64, u64)> {
    let len_a = std::fs::metadata(a)
        .with_context(|| format!("stat {}", a.display()))?
        .len();
    let len_b = std::fs::metadata(b)
        .with_context(|| format!("stat {}", b.display()))?
        .len();
    if len_a != len_b {
        return Ok((false, len_a, len_b, 0, 0));
    }
    let mut fa = std::fs::File::open(a).with_context(|| format!("open {}", a.display()))?;
    let mut fb = std::fs::File::open(b).with_context(|| format!("open {}", b.display()))?;
    let mut buf_a = vec![0u8; COMPARE_CHUNK_BYTES];
    let mut buf_b = vec![0u8; COMPARE_CHUNK_BYTES];
    let mut identical = true;
    let mut dig_a = fnv1a64(&[]);
    let mut dig_b = fnv1a64(&[]);
    let mut remaining = len_a;
    while remaining > 0 {
        let want = remaining.min(COMPARE_CHUNK_BYTES as u64) as usize;
        read_exact_up_to(&mut fa, &mut buf_a[..want])?;
        read_exact_up_to(&mut fb, &mut buf_b[..want])?;
        if buf_a[..want] != buf_b[..want] {
            identical = false;
        }
        dig_a = fnv1a64(&buf_a[..want]) ^ combine(dig_a);
        dig_b = fnv1a64(&buf_b[..want]) ^ combine(dig_b);
        remaining -= want as u64;
    }
    Ok((identical, len_a, len_b, dig_a, dig_b))
}

/// Ordered-chain combine for streaming FNV: fold the running state into the
/// next chunk's digest so chunk order matters.
fn combine(state: u64) -> u64 {
    state.wrapping_mul(0x0000_0100_0000_01b3) ^ 0x9E37_79B9_7F4A_7C15
}

fn read_exact_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> Result<()> {
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = std::io::Read::read(file, &mut buf[filled..])?;
        if n == 0 {
            bail!("unexpected EOF while comparing outputs");
        }
        filled += n;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a64_matches_known_vector() {
        // FNV-1a 64 of "a" (public test vector from the reference spec).
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        // Chained form must equal the single-slice form.
        assert_eq!(fnv1a64_chain(&[b"ab", b"cd"]), fnv1a64(b"abcd"));
    }

    #[test]
    fn kill_threshold_default_stays_within_flush_grid() {
        // The default kill point must be reachable by whole flush batches and
        // strictly below the tile total, so the kill really happens mid-render.
        let flush_every = 8u32;
        for total in [72u64, 256, 1770, 6912] {
            let ka = (total / 4).clamp(u64::from(flush_every) * 2, u64::MAX);
            assert!(ka >= u64::from(flush_every) * 2);
            assert!(ka < total, "threshold {ka} must be < total {total}");
        }
    }

    #[test]
    fn plan_spills_for_gigapixel_canvas_under_modest_cap() {
        let cfg = SceneConfig {
            out_w: 30000,
            out_h: 15000,
            images: 5,
            img_w: 1024,
            img_h: 512,
            requested_tile: 512,
        };
        let cap = 12u64 * 1024 * 1024 * 1024;
        let plan = plan_render(&cfg, cap);
        assert!(plan.within_budget);
        assert!(plan.spill_to_disk, "the 450MP canvas must spill to disk");
        let (tx, ty, total) = tiles_for(cfg.out_w, cfg.out_h, plan.effective_tile);
        assert_eq!(plan.effective_tile, 512);
        assert_eq!((tx, ty, total), (59, 30, 1770));
    }

    #[test]
    fn compare_detects_mismatch_and_matches_identical() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        let b = dir.path().join("b.bin");
        let c = dir.path().join("c.bin");
        std::fs::write(&a, vec![1u8; 64 * 1024]).unwrap();
        std::fs::write(&b, vec![1u8; 64 * 1024]).unwrap();
        let mut differing = vec![1u8; 64 * 1024];
        differing[63 * 1024 + 5] = 2;
        std::fs::write(&c, differing).unwrap();
        let (same, la, lb, _, _) = compare_files_streaming(&a, &b).unwrap();
        assert!(same && la == lb && la == 64 * 1024);
        let (same, la, lb, _, _) = compare_files_streaming(&a, &c).unwrap();
        assert!(!same && la == lb);
    }
}
