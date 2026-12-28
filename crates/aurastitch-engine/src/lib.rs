use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use anyhow::Context as _;
use aurastitch_storage::{DirTileStore, PixelFormat, StorageError, TileStoreMetaV1, TiledStore};
use serde::{Deserialize, Serialize};

pub mod daemon;
pub mod hooks;
mod sleep_inhibit;

/// Shared, STRICT option parsers for CLI/daemon/engine entry points.
///
/// Historically each binary re-implemented these with drift: invalid values
/// were an error in `stitch` but silently fell back to defaults in `batch` and
/// the daemon. Invalid config is an error everywhere now (same principle as
/// `adapters.json`).
pub mod parse {
    use aurastitch_core::ba_backend::BaBackend;
    use aurastitch_core::export::options::{BigTiffMode, TiffCompression};

    pub fn ba_backend(s: &str) -> anyhow::Result<BaBackend> {
        match s.trim().to_ascii_lowercase().as_str() {
            "noop" => Ok(BaBackend::Noop),
            "in-process" | "in_process" | "inprocess" => Ok(BaBackend::InProcess),
            other => {
                anyhow::bail!("unsupported --ba-backend '{other}' (supported: in-process|noop)")
            }
        }
    }

    pub fn bigtiff(s: &str) -> anyhow::Result<BigTiffMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "on" => Ok(BigTiffMode::On),
            "off" => Ok(BigTiffMode::Off),
            "auto" => Ok(BigTiffMode::Auto),
            other => anyhow::bail!("unsupported --bigtiff '{other}' (supported: auto|on|off)"),
        }
    }

    pub fn tiff_compression(s: &str) -> anyhow::Result<TiffCompression> {
        match s.trim().to_ascii_lowercase().as_str() {
            "zip" | "deflate" => Ok(TiffCompression::Deflate),
            "lzw" => Ok(TiffCompression::Lzw),
            "jxl" => Ok(TiffCompression::JpegXl),
            "none" | "off" => Ok(TiffCompression::None),
            other => anyhow::bail!(
                "unsupported --compression '{other}' (supported: zip|deflate|lzw|none|jxl)"
            ),
        }
    }

    /// `--gpu off|cpu|cpu_only` / `prefer|on|auto` / `device:<id>`.
    pub fn gpu_selection(arg: &str) -> anyhow::Result<(bool, Option<String>)> {
        let trimmed = arg.trim();
        let lowered = trimmed.to_ascii_lowercase();
        match lowered.as_str() {
            "off" | "cpu" | "cpu_only" => Ok((false, None)),
            "prefer" | "on" | "auto" => Ok((true, None)),
            _ if lowered.starts_with("device:") => {
                let id = trimmed["device:".len()..].trim();
                anyhow::ensure!(
                    !id.is_empty(),
                    "--gpu device:<id> requires a non-empty device id"
                );
                Ok((true, Some(id.to_string())))
            }
            other => anyhow::bail!(
                "unsupported --gpu {other} (supported: off|prefer (alias: on), device:<id>)"
            ),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EngineRunConfig {
    pub project_path: PathBuf,
    pub out_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub scratch_dir: Option<PathBuf>,
    /// Treat `cache_dir` as a shared cache (integrity-first, concurrent-writer safe).
    pub shared_cache: bool,
    pub resume: bool,
    pub checkpoint_every_tiles: u32,
    pub tile_size: u32,
    pub ram_budget_bytes: Option<u64>,
    pub gpu: bool,
    pub gpu_device_id: Option<String>,
    pub vram_cap_bytes: Option<u64>,
    pub tiff_opts: aurastitch_core::export::options::TiffOptions,
    pub ba_backend: aurastitch_core::ba_backend::BaBackend,
    pub stop_after_tiles: Option<u32>,

    /// External pre/post hooks (opt-in; disabled by default).
    pub hooks: EngineHookSettings,
}

#[derive(Debug, Clone)]
pub struct EngineHookSettings {
    /// Master enable switch for hook execution.
    pub enabled: bool,

    /// Load hook definitions from the per-user config file.
    pub allow_user_config: bool,

    /// Load hook definitions from the per-project config file.
    pub allow_project_config: bool,

    /// Optional override for the user hooks config path.
    pub user_config_path: Option<PathBuf>,

    /// Optional override for the project hooks config path.
    pub project_config_path: Option<PathBuf>,
}

impl Default for EngineHookSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_user_config: true,
            allow_project_config: true,
            user_config_path: None,
            project_config_path: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineRenderSettingsV1 {
    pub tile_size: u32,
    pub tiff_opts: aurastitch_core::export::options::TiffOptions,
    pub output_format: String,
    pub output_colorspace: String,
    pub input_assume: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderCheckpointV1 {
    pub version: u32, // = 1
    pub project_hash_sha256: String,
    pub settings_hash_sha256: String,
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    pub completed_tiles: Vec<(u32, u32)>, // (tx,ty)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineReportV1 {
    pub version: u32, // = 1
    pub project: String,
    pub out_dir: String,
    pub output_path: String,
    pub output_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_store_dir: Option<String>,
    pub render_stopped_early: bool,
    /// True when the render was stopped via an explicit cancellation request
    /// (job.cancel or daemon shutdown). The checkpoint remains resumable.
    #[serde(default)]
    pub cancelled: bool,
    pub tiles_written: u32,
    pub run_report: Option<aurastitch_metrics::RunReport>,
    #[serde(default)]
    pub memory_budget: Option<aurastitch_core::render::MemoryBudgetDecision>,
    pub started_at: String,
    pub finished_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EngineProgressEvent {
    pub stage: String,
    /// Overall progress in [0,1].
    pub progress: f32,
    #[serde(default)]
    pub eta_ms: Option<u64>,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("render stopped early after {tiles_written} tiles (requested)")]
    StoppedEarly { tiles_written: u32 },
    #[error("render cancelled after {tiles_written} tiles")]
    Cancelled { tiles_written: u32 },
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn sha256_file_hex(path: &Path) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = sha2::Sha256::new();
    let mut buf = [0u8; 1024 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

use aurastitch_metrics::now_rfc3339_utc_or_epoch as now_rfc3339_utc;

#[derive(Debug)]
struct CacheWriterLock {
    // The persistent lock file is never unlinked: replacing the inode would
    // allow concurrent owners. Closing the handle releases the OS lock.
    _file: std::fs::File,
}

fn cache_writer_lock_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(".aurastitch-cache-writer.lock")
}

fn cache_lock_timeout() -> Duration {
    Duration::from_millis(
        std::env::var("AURASTITCH_CACHE_LOCK_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(30_000),
    )
}

fn acquire_cache_writer_lock(
    cache_dir: &Path,
    project_path: &Path,
    out_dir: &Path,
) -> anyhow::Result<CacheWriterLock> {
    use std::io::Write as _;
    std::fs::create_dir_all(cache_dir)
        .with_context(|| format!("create {}", cache_dir.display()))?;
    let lock_path = cache_writer_lock_path(cache_dir);
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open {}", lock_path.display()))?;
    let start = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => {
                file.set_len(0)?;
                writeln!(
                    file,
                    "pid={} acquired_at={:?}\nproject={}\nout_dir={}",
                    std::process::id(),
                    SystemTime::now(),
                    project_path.display(),
                    out_dir.display()
                )?;
                return Ok(CacheWriterLock { _file: file });
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= cache_lock_timeout() {
                    let owner = std::fs::read_to_string(&lock_path).unwrap_or_default();
                    anyhow::bail!("E_CACHE_LOCKED: cache is in use by another writer: {} (owner info: {})\nHint: run with shared_cache=true for concurrent writers, or use a different cache_dir.", lock_path.display(), owner.trim());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("lock {}", lock_path.display()))
            }
        }
    }
}

fn core_output_metadata_from_project(
    proj: &aurastitch_project::AuraProjectV1,
) -> aurastitch_core::export::metadata::OutputMetadata {
    let mut out = aurastitch_core::export::metadata::OutputMetadata::default();
    // Metadata flags (the one additive engine semantic in the
    // milestone): `None` (projects that never saved the Metadata panel) keeps
    // the historical embed-when-present behavior so existing outputs stay
    // byte-identical; `Some(false)` suppresses the tags at export.
    if proj.metadata.use_source_gps.unwrap_or(true) {
        if let Some(gps) = proj.metadata.gps.as_ref() {
            out.gps = Some(aurastitch_core::export::metadata::GpsMetadata {
                lat_deg: gps.lat_deg,
                lon_deg: gps.lon_deg,
                alt_m: gps.alt_m,
            });
        }
    }
    if proj.metadata.use_source_orientation.unwrap_or(true) {
        out.heading_deg = proj.metadata.heading_deg;
        out.pitch_deg = proj.metadata.pitch_deg;
        out.roll_deg = proj.metadata.roll_deg;
    }
    out
}

/// The source camera EXIF an output carries (make, model, capture date,
/// aperture and ISO): taken from the first image with EXIF, plus the project
/// GPS under the same `use_source_gps` flag as the XMP. `None` when the project
/// opts out (`metadata.copy_source_exif = false`) or no source has EXIF.
pub fn build_exif_for_output(
    proj: &aurastitch_project::AuraProjectV1,
) -> Option<aurastitch_core::export::exif::OutputExif> {
    proj.output_exif()
}

/// Embeds [`build_exif_for_output`] into a finished output file (JPEG, PNG,
/// classic TIFF; other formats are left unchanged).
pub fn embed_output_exif(
    proj: &aurastitch_project::AuraProjectV1,
    path: &Path,
) -> anyhow::Result<bool> {
    match build_exif_for_output(proj) {
        Some(exif) => aurastitch_core::export::exif::embed_exif_in_file(path, &exif),
        None => Ok(false),
    }
}

/// The unified output-XMP gate shared by the engine/daemon/desktop Create
/// flows: metadata-presence (non-default `OutputMetadata` after the
/// use_source_gps/use_source_orientation flags) OR photosphere (spherical 2:1
/// equirectangular output). `None` = write the file without XMP, which keeps
/// the no-metadata output byte-identical to the plain writers. The desktop
/// create flow reuses this helper.
pub fn build_xmp_for_output(
    proj: &aurastitch_project::AuraProjectV1,
    w: u32,
    h: u32,
) -> Option<String> {
    let meta = core_output_metadata_from_project(proj);
    let photosphere = proj.editor.projection == aurastitch_core::Projection::Spherical
        && w > 0
        && h > 0
        && w == h.saturating_mul(2);
    if meta == aurastitch_core::export::metadata::OutputMetadata::default() && !photosphere {
        return None;
    }
    Some(aurastitch_core::export::metadata::build_xmp_packet(
        &meta,
        w,
        h,
        photosphere,
    ))
}

fn runtime_root(cfg: &EngineRunConfig) -> PathBuf {
    cfg.scratch_dir
        .clone()
        .unwrap_or_else(|| cfg.out_dir.clone())
}

fn checkpoint_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("render_state.json")
}

fn tiles_root(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(".aurastitch-tiles-rgb16")
}

fn normalize_engine_output_format(fmt: &str) -> anyhow::Result<&'static str> {
    match fmt.trim().to_ascii_lowercase().as_str() {
        "png" => Ok("png"),
        "png16" => Ok("png16"),
        "jpg" | "jpeg" => Ok("jpeg"),
        "tif" | "tiff" | "tiff16" => Ok("tiff16"),
        "jxl" => Ok("jxl"),
        "jxl16" => Ok("jxl16"),
        "jp2" | "j2k" => Ok("jp2"),
        other => anyhow::bail!(
            "unsupported output.format='{other}' for aurastitch-engine (supported: png|png16|jpg|jxl|jxl16|jp2|tiff16); use the CLI `export` command for exr/tiff32f/dng"
        ),
    }
}

fn output_path_default(out_dir: &Path, output_format_norm: &str) -> PathBuf {
    let ext = match output_format_norm {
        "jpeg" => "jpg",
        "png" | "png16" => "png",
        "jxl" | "jxl16" => "jxl",
        "jp2" => "jp2",
        _ => "tif",
    };
    out_dir.join(format!("panorama.{ext}"))
}

fn tile_store_root_for_out_dir(out_dir: &Path) -> PathBuf {
    let default_root = tiles_root(out_dir);
    if default_root.is_dir() {
        return default_root;
    }
    let report_path = out_dir.join("report.json");
    if let Ok(bytes) = std::fs::read(&report_path) {
        if let Ok(report) = serde_json::from_slice::<EngineReportV1>(&bytes) {
            if let Some(tile_store_dir) = report.tile_store_dir {
                let candidate = PathBuf::from(tile_store_dir);
                if candidate.is_dir() {
                    return candidate;
                }
            }
        }
    }
    default_root
}

fn load_checkpoint(path: &Path) -> anyhow::Result<RenderCheckpointV1> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let ck: RenderCheckpointV1 =
        serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
    anyhow::ensure!(
        ck.version == 1,
        "unsupported checkpoint version {}",
        ck.version
    );
    Ok(ck)
}

fn save_checkpoint(path: &Path, ck: &RenderCheckpointV1) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(ck)?;
    // Crash-safe: write to a temp file and atomically replace.
    aurastitch_project::project_fs::write_file_atomic(path, &bytes, false)
        .with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn u16s_to_le_bytes(src: &[u16]) -> Vec<u8> {
    let mut out = vec![0u8; src.len() * 2];
    for (i, v) in src.iter().enumerate() {
        let b = v.to_le_bytes();
        out[i * 2] = b[0];
        out[i * 2 + 1] = b[1];
    }
    out
}

fn tile_coords_for_xy(tile_size: u32, x0: u32, y0: u32) -> (u32, u32) {
    (x0 / tile_size.max(1), y0 / tile_size.max(1))
}

fn hole_fill_from_project(
    photometric: &aurastitch_project::PhotometricSettingsV1,
) -> aurastitch_core::fill::HoleFillParams {
    match photometric.hole_fill.as_str() {
        "diffuse" => aurastitch_core::fill::HoleFillParams {
            mode: aurastitch_core::fill::HoleFillMode::Diffuse,
            iterations: photometric.hole_fill_iterations.max(1),
            max_area: photometric.hole_fill_max_area.max(1),
        },
        _ => aurastitch_core::fill::HoleFillParams::default(),
    }
}

struct TileStoreOutputRgb16<'a> {
    store: DirTileStore,
    tile_size: u32,
    checkpoint_path: PathBuf,
    checkpoint: RenderCheckpointV1,
    completed: BTreeSet<(u32, u32)>,
    checkpoint_every: u32,
    tiles_written: u32,
    stop_after_tiles: Option<u32>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,

    // Progress reporting (optional).
    on_progress: Option<&'a mut (dyn FnMut(EngineProgressEvent) + Send)>,
    total_tiles: u32,
    render_started: Option<Instant>,
    completed_at_render_start: u32,
    render_progress_base: f32,
    render_progress_span: f32,
}

impl<'a> TileStoreOutputRgb16<'a> {
    fn emit(&mut self, stage: &str, progress: f32, eta_ms: Option<u64>) {
        let Some(cb) = self.on_progress.as_deref_mut() else {
            return;
        };
        cb(EngineProgressEvent {
            stage: stage.to_string(),
            progress: progress.clamp(0.0, 1.0),
            eta_ms,
        });
    }

    fn record_tile_done(&mut self, tx: u32, ty: u32) -> anyhow::Result<()> {
        self.completed.insert((tx, ty));
        self.tiles_written += 1;

        // Emit render progress as tiles are persisted.
        if self.render_started.is_none() {
            self.render_started = Some(Instant::now());
        }
        let done_tiles = self.completed.len() as u32;
        let total_tiles = self.total_tiles.max(1);
        let frac = (done_tiles as f32 / total_tiles as f32).clamp(0.0, 1.0);
        let overall = self.render_progress_base + frac * self.render_progress_span;

        let eta_ms = if let (Some(t0), true) = (self.render_started, done_tiles > 0) {
            let done_new = done_tiles.saturating_sub(self.completed_at_render_start);
            if done_new > 0 {
                let elapsed_ms = t0.elapsed().as_millis() as u64;
                let per_tile_ms = elapsed_ms / (done_new as u64);
                let remaining = total_tiles.saturating_sub(done_tiles) as u64;
                Some(remaining.saturating_mul(per_tile_ms))
            } else {
                None
            }
        } else {
            None
        };
        self.emit("render_tiles", overall, eta_ms);

        if self.checkpoint_every.max(1) == 1
            || self.tiles_written.is_multiple_of(self.checkpoint_every)
        {
            self.checkpoint.completed_tiles = self.completed.iter().copied().collect();
            save_checkpoint(&self.checkpoint_path, &self.checkpoint)?;
        }
        Ok(())
    }
}

impl aurastitch_core::render::TiledOutputRgb16 for TileStoreOutputRgb16<'_> {
    fn init(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        let m = self.store.meta();
        if m.width != width || m.height != height {
            return Err(aurastitch_core::render::TiledOutputError::InvalidInput {
                message: format!(
                    "tile store dimensions mismatch: store {}x{} render {}x{}",
                    m.width, m.height, width, height
                ),
            });
        }
        Ok(())
    }

    fn dimensions(&self) -> Option<(u32, u32)> {
        Some((self.store.meta().width, self.store.meta().height))
    }

    fn write_tile_rgb16(
        &mut self,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgb16: &[u16],
    ) -> Result<(), aurastitch_core::render::TiledOutputError> {
        if let Some(cancel) = self.cancel.as_ref() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(aurastitch_core::render::TiledOutputError::Cancelled);
            }
        }
        if let Some(limit) = self.stop_after_tiles {
            if self.tiles_written >= limit {
                return Err(aurastitch_core::render::TiledOutputError::StoppedEarly);
            }
        }

        let (tx, ty) = tile_coords_for_xy(self.tile_size, x, y);
        let expected_px = (w as usize) * (h as usize);
        let expected = expected_px * 3;
        if rgb16.len() != expected {
            return Err(
                aurastitch_core::render::TiledOutputError::TileSizeMismatch {
                    expected: expected * 2,
                    got: rgb16.len() * 2,
                },
            );
        }
        let bytes = u16s_to_le_bytes(rgb16);
        self.store.write_tile(tx, ty, &bytes).map_err(|e| {
            aurastitch_core::render::TiledOutputError::InvalidInput {
                message: format!("tile write failed: {e}"),
            }
        })?;
        self.record_tile_done(tx, ty).map_err(|e| {
            aurastitch_core::render::TiledOutputError::InvalidInput {
                message: format!("checkpoint write failed: {e}"),
            }
        })?;
        Ok(())
    }
}

fn assemble_tiff_from_tiles(
    store_root: PathBuf,
    output_path: &Path,
    tiff_opts: aurastitch_core::export::options::TiffOptions,
    project_for_xmp: Option<&aurastitch_project::AuraProjectV1>,
) -> anyhow::Result<String> {
    let store = DirTileStore::open(store_root)?;
    let meta = store.meta().clone();
    // XMP follows the same rule as the JPEG/PNG engine paths (build_xmp_for_output):
    // embedded only when project metadata or a photosphere aspect is present.
    let xmp =
        project_for_xmp.and_then(|project| build_xmp_for_output(project, meta.width, meta.height));
    anyhow::ensure!(
        meta.format == PixelFormat::Rgb16,
        "tile store must be Rgb16"
    );

    let mut reader = aurastitch_storage::CachedTileReader::new(store, 64 * 1024 * 1024)?;
    let tile_size = meta.tile_size;
    let (grid_w, _grid_h) = meta.grid();
    let w = meta.width;
    let row_samples = (w as usize) * 3;

    aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_row_reader_icc_xmp(
        output_path,
        meta.width,
        meta.height,
        tiff_opts,
        None,
        xmp.as_deref(),
        move |y, row| {
            if row.len() != row_samples {
                anyhow::bail!("row slice size mismatch");
            }
            row.fill(0);
            let ty = y / tile_size;
            let in_y = y % tile_size;
            let mut out_x = 0usize;
            for tx in 0..grid_w {
                let tile_bytes = reader.read_tile(tx, ty)?;
                let (tw, _th) = meta.tile_dimensions(tx, ty)?;
                let tw = tw as usize;
                let row_bytes = tw * 3 * 2;
                let off = (in_y as usize) * row_bytes;
                anyhow::ensure!(
                    off + row_bytes <= tile_bytes.len(),
                    "tile slice out of bounds: tx={tx} ty={ty} off={off} row_bytes={row_bytes} tile_bytes={}",
                    tile_bytes.len()
                );
                let slice = &tile_bytes[off..off + row_bytes];
                anyhow::ensure!(out_x + tw * 3 <= row.len(), "row overflow");
                for i in 0..(tw * 3) {
                    let b0 = slice[i * 2];
                    let b1 = slice[i * 2 + 1];
                    row[out_x + i] = u16::from_le_bytes([b0, b1]);
                }
                out_x += tw * 3;
            }
            Ok(())
        },
    )?;
    sha256_file_hex(output_path)
}

fn assemble_rgb8_from_tiles(
    store_root: PathBuf,
    dither: aurastitch_core::dither::DitherMode,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let store = DirTileStore::open(store_root)?;
    let meta = store.meta().clone();
    anyhow::ensure!(
        meta.format == PixelFormat::Rgb16,
        "tile store must be Rgb16"
    );
    let mut reader = aurastitch_storage::CachedTileReader::new(store, 64 * 1024 * 1024)?;
    let tile_size = meta.tile_size;
    let (grid_w, _grid_h) = meta.grid();
    let w = meta.width;
    let h = meta.height;

    let mut out = vec![0u8; (w as usize) * (h as usize) * 3];
    let mut row_u16 = vec![0u16; (w as usize) * 3];
    let mut quantizer = aurastitch_core::dither::Rgb16RowQuantizer::new(w, dither);

    for y in 0..h {
        row_u16.fill(0);
        let ty = y / tile_size;
        let in_y = y % tile_size;
        let mut out_x = 0usize;
        for tx in 0..grid_w {
            let tile_bytes = reader.read_tile(tx, ty)?;
            let (tw, _th) = meta.tile_dimensions(tx, ty)?;
            let tw = tw as usize;
            let row_bytes = tw * 3 * 2;
            let off = (in_y as usize) * row_bytes;
            anyhow::ensure!(
                off + row_bytes <= tile_bytes.len(),
                "tile slice out of bounds: tx={tx} ty={ty} off={off} row_bytes={row_bytes} tile_bytes={}",
                tile_bytes.len()
            );
            let slice = &tile_bytes[off..off + row_bytes];
            anyhow::ensure!(out_x + tw * 3 <= row_u16.len(), "row overflow");
            for i in 0..(tw * 3) {
                let b0 = slice[i * 2];
                let b1 = slice[i * 2 + 1];
                row_u16[out_x + i] = u16::from_le_bytes([b0, b1]);
            }
            out_x += tw * 3;
        }

        let row_off = (y as usize) * (w as usize) * 3;
        // Off reproduces the historical `(u16 / 257) as u8` byte-for-byte;
        // ordered/error-diffusion modes dither the u16→u8 boundary.
        quantizer.push_row(&row_u16, &mut out[row_off..row_off + (w as usize) * 3]);
    }

    Ok((w, h, out))
}

/// The engine's 8-bit PNG writer: the historical 3-channel RGB encoder with
/// the optional XMP packet spliced as an iTXt chunk (ADR-0028 follow-up:
/// bring the engine's `png` arm under the same `build_xmp_for_output` gate
/// as its jpeg/jxl/jp2/tiff arms). `None` keeps the output byte-identical to
/// the plain encoder.
///
/// Note: the engine assembles 3-channel RGB pixels, and core's
/// `write_rgba8_png_with_icc_and_xmp` emits a 4-channel RGBA PNG — routing
/// this arm through it would flip the PNG color type on every engine png
/// output, so the XMP insertion rides the same pub metadata helper
/// (`png_insert_xmp_itxt`) the `_with_xmp` writer variants use internally
/// instead. `png16` uses core's `write_rgb16_png_with_icc_and_xmp` directly.
pub(crate) fn write_rgb8_png_with_xmp(
    path: &Path,
    w: u32,
    h: u32,
    rgb: &[u8],
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    if (w as usize).saturating_mul(h as usize).saturating_mul(3) != rgb.len() {
        anyhow::bail!("rgb buffer length mismatch for {w}x{h}");
    }
    use image::ImageEncoder as _;
    let mut bytes = Vec::new();
    {
        let enc = image::codecs::png::PngEncoder::new(&mut bytes);
        enc.write_image(rgb, w, h, image::ExtendedColorType::Rgb8)?;
    }
    let bytes = match xmp_packet {
        Some(xmp) => aurastitch_core::export::metadata::png_insert_xmp_itxt(&bytes, xmp)?,
        None => bytes,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, &bytes)?;
    Ok(())
}

/// Write an exposure-fused LDR panorama (opaque RGBA8 from
/// `merge_hdr_blend_planes`) in the engine's resolved output format,
/// mirroring the engine's own main-output writers arm-for-arm so the merged
/// overwrite stays container-faithful: rgb8 writers for the 8-bit formats
/// (JPEG quality 92 like the engine main path), the same v*257 full-range
/// promotion into the 16-bit formats the engine main paths use, and
/// `cfg.tiff_opts` for the tiff16 container. True-HDR merges never route
/// here (they are written as 32-bit-float TIFFs by the caller).
fn write_engine_fused_ldr_output(
    path: &Path,
    output_format: &str,
    fused: &image::RgbaImage,
    tiff_opts: aurastitch_core::export::options::TiffOptions,
    xmp_packet: Option<&str>,
) -> anyhow::Result<()> {
    let (w, h) = fused.dimensions();
    let px = fused.as_raw().as_chunks::<4>().0;
    let rgb8: Vec<u8> = px.iter().flat_map(|p| p[..3].to_vec()).collect();
    let rgb16: Vec<u16> = px
        .iter()
        .flat_map(|p| p[..3].iter().map(|&v| u16::from(v) * 257))
        .collect();
    match output_format {
        "jpeg" => match xmp_packet {
            Some(xmp) => aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                path,
                w,
                h,
                &rgb8,
                aurastitch_core::export::options::JpegOptions {
                    quality: 92,
                    ..Default::default()
                },
                xmp,
            ),
            None => aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                path,
                w,
                h,
                &rgb8,
                aurastitch_core::export::options::JpegOptions {
                    quality: 92,
                    ..Default::default()
                },
            ),
        },
        "png" => write_rgb8_png_with_xmp(path, w, h, &rgb8, xmp_packet),
        "jxl" => aurastitch_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
            path,
            w,
            h,
            &rgb8,
            aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
            xmp_packet,
        ),
        "jp2" => aurastitch_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
            path, w, h, &rgb8, xmp_packet,
        ),
        "png16" => aurastitch_core::export::formats::png::write_rgb16_png_with_icc_and_xmp(
            path, w, h, &rgb16, None, xmp_packet,
        ),
        "jxl16" => aurastitch_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
            path,
            w,
            h,
            &rgb16,
            aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
            xmp_packet,
        ),
        "tiff16" => aurastitch_core::export::formats::tiff::write_rgb16_tiff_with_icc(
            path, w, h, &rgb16, tiff_opts, None,
        ),
        other => anyhow::bail!("unexpected engine output format '{other}' for the fused output"),
    }
}

/// Assemble the tile store's native 16-bit samples verbatim (the tiff16
/// route: no dither, no rescale). Used by the 16-bit `png16`/`jxl16` export
/// arms, mirroring [`assemble_rgb8_from_tiles`] minus the quantizer.
fn assemble_rgb16_from_tiles(store_root: PathBuf) -> anyhow::Result<(u32, u32, Vec<u16>)> {
    let store = DirTileStore::open(store_root)?;
    let meta = store.meta().clone();
    anyhow::ensure!(
        meta.format == PixelFormat::Rgb16,
        "tile store must be Rgb16"
    );
    let mut reader = aurastitch_storage::CachedTileReader::new(store, 64 * 1024 * 1024)?;
    let tile_size = meta.tile_size;
    let (grid_w, _grid_h) = meta.grid();
    let w = meta.width;
    let h = meta.height;

    let mut out = vec![0u16; (w as usize) * (h as usize) * 3];
    for y in 0..h {
        let ty = y / tile_size;
        let in_y = y % tile_size;
        let mut out_x = 0usize;
        for tx in 0..grid_w {
            let tile_bytes = reader.read_tile(tx, ty)?;
            let (tw, _th) = meta.tile_dimensions(tx, ty)?;
            let tw = tw as usize;
            let row_bytes = tw * 3 * 2;
            let off = (in_y as usize) * row_bytes;
            anyhow::ensure!(
                off + row_bytes <= tile_bytes.len(),
                "tile slice out of bounds: tx={tx} ty={ty} off={off} row_bytes={row_bytes} tile_bytes={}",
                tile_bytes.len()
            );
            let slice = &tile_bytes[off..off + row_bytes];
            anyhow::ensure!(out_x + tw * 3 <= (w as usize) * 3, "row overflow");
            let row_off = (y as usize) * (w as usize) * 3;
            for i in 0..(tw * 3) {
                out[row_off + out_x + i] = u16::from_le_bytes([slice[i * 2], slice[i * 2 + 1]]);
            }
            out_x += tw * 3;
        }
    }

    Ok((w, h, out))
}

pub fn run_project_with_progress(
    cfg: EngineRunConfig,
    on_progress: Option<&mut (dyn FnMut(EngineProgressEvent) + Send)>,
) -> anyhow::Result<EngineReportV1> {
    run_project_with_progress_and_cancel(cfg, None, on_progress)
}

/// Like [`run_project_with_progress`], but the render observes `cancel` at tile
/// boundaries: on cancellation the checkpoint is saved (resumable), a report
/// with `cancelled: true` is written, and `EngineError::Cancelled` is returned.
pub fn run_project_with_progress_and_cancel(
    cfg: EngineRunConfig,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    mut on_progress: Option<&mut (dyn FnMut(EngineProgressEvent) + Send)>,
) -> anyhow::Result<EngineReportV1> {
    std::fs::create_dir_all(&cfg.out_dir)?;
    std::fs::create_dir_all(&cfg.cache_dir)?;

    // Note: we acquire the non-shared cache writer lock only after pre-hooks have run (if any),
    // so external scripts do not hold the cache lock while they execute.

    let runtime_dir = runtime_root(&cfg);
    std::fs::create_dir_all(&runtime_dir)?;

    if let Some(cb) = on_progress.as_deref_mut() {
        cb(EngineProgressEvent {
            stage: "load_project".to_string(),
            progress: 0.0,
            eta_ms: None,
        });
    }

    let started_at = now_rfc3339_utc();
    let t_total = Instant::now();
    let _sleep_inhibitor =
        sleep_inhibit::SleepInhibitor::acquire_best_effort("AuraStitch final render");

    let project_bytes = aurastitch_core::input_guard::read_regular_file(&cfg.project_path)
        .with_context(|| cfg.project_path.display().to_string())?;
    let project_hash = sha256_hex(&project_bytes);
    let project: aurastitch_project::AuraProjectV1 =
        aurastitch_project::AuraProjectV1::parse_bytes(&project_bytes)
            .context("parse project json")?;

    if let Some(cb) = on_progress.as_deref_mut() {
        cb(EngineProgressEvent {
            stage: "load_project".to_string(),
            progress: 0.05,
            eta_ms: None,
        });
    }

    let (w, h) = project.editor.output_size();
    anyhow::ensure!(w > 0 && h > 0, "project output size must be non-zero");

    // Optional blend planes: the project field drives emission after the main
    // output is assembled. Fail fast here — before hooks, cache locks, or
    // render time — when patches meet more than one blend plane, so a batch job
    // reports the actionable error instead of burning a full render first. The
    // HDR flag shares the gate: it names the SAME `<stem>_exposure_<n>.tif` files
    // in float form.
    if project.output.blend_planes || project.output.hdr_blend_planes {
        aurastitch_pipeline::blend_planes::validate_patches_single_plane_precondition(&project)?;
    }

    // HDR blend planes + merge using: the engine parses the
    // project JSON without the schema's `validate_basic`, so HDR-flagged
    // projects re-run it here — inheriting the exact schema gates the desktop
    // validation enforces (DNG rejection, LDR/HDR mutual exclusion,
    // merge_using needs planes, merge_using vs hdr_workflow) with identical
    // messages — plus the preflight true-HDR float-container gate (the
    // merged panorama REPLACES the main output; a low-dynamic-range
    // container would clip the radiance; the engine writes the merged
    // true-HDR panorama as a 32-bit-float TIFF like the desktop's non-EXR
    // arm, so the TIFF family is its float-capable set). Default off = this
    // block never runs.
    if project.output.hdr_blend_planes || project.photometric.hdr_merge_using.is_some() {
        project.validate_basic().context("invalid project")?;
        if project.photometric.hdr_merge_using == Some(aurastitch_core::hdr::HdrMergeUsing::TrueHdr)
        {
            let fmt = project.output.format.to_ascii_lowercase();
            anyhow::ensure!(
                matches!(
                    fmt.as_str(),
                    "exr" | "tiff" | "tiff16" | "tiff16f" | "tiff32f"
                ),
                "HDR merge using 'true_hdr' produces a float radiance panorama, \
                 but output.format='{fmt}' is a low-dynamic-range container; \
                 set output.format to 'tiff' (the merged panorama is written as \
                 a 32-bit-float TIFF), or use \
                 photometric.hdr_merge_using='exposure_fusion' for LDR output"
            );
        }
    }

    let memory_budget = cfg.ram_budget_bytes.map(|cap| {
        aurastitch_core::render::plan_memory_budget(aurastitch_core::render::MemoryBudgetRequest {
            // The RGB16 inner renders its tiles sequentially (only the u8
            // inner runs the worker pool), so its working set is NOT
            // multiplied by a worker count: planning for the u8 pool's
            // thread count here would reject RAM caps this single-threaded
            // render fits.
            threads: 1,
            width: w,
            height: h,
            pixel_layout: aurastitch_core::render::RenderPixelLayout::Rgb16,
            requested_tile_size: cfg.tile_size.max(1),
            min_tile_size: 16,
            scratch_tiles: 12,
            prefer_spill_to_disk: true,
            cap_bytes: Some(cap),
        })
    });
    if let Some(d) = memory_budget.as_ref() {
        anyhow::ensure!(
            d.within_budget,
            "RAM cap too low: cap={} estimated_peak={} min_tile={}",
            d.cap_bytes.unwrap_or(0),
            d.estimated_peak_bytes,
            d.effective_tile_size
        );
        tracing::info!(
            cap_bytes = d.cap_bytes.unwrap_or(0),
            tile_size = d.effective_tile_size,
            spill_to_disk = d.spill_to_disk,
            estimated_peak_bytes = d.estimated_peak_bytes,
            "engine memory budget decision"
        );
    }
    let effective_tile_size = memory_budget
        .as_ref()
        .map(|d| d.effective_tile_size)
        .unwrap_or_else(|| cfg.tile_size.max(1));

    let settings = EngineRenderSettingsV1 {
        tile_size: effective_tile_size,
        tiff_opts: cfg.tiff_opts,
        output_format: normalize_engine_output_format(&project.output.format)?.to_string(),
        output_colorspace: project.output.colorspace.clone(),
        input_assume: project.output.input_assume.clone(),
    };
    let settings_bytes =
        serde_json::to_vec(&(aurastitch_pipeline::RENDER_TILE_COMPATIBILITY, &settings))?;
    let settings_hash = sha256_hex(&settings_bytes);
    let output_path = output_path_default(&cfg.out_dir, &settings.output_format);

    let loaded_hooks = hooks::load_hooks_for_job(&cfg.hooks, &cfg.project_path)?;
    if cfg.hooks.enabled {
        tracing::warn!(
            "hooks are enabled: external commands will run outside determinism guarantees; see docs/automation_hooks.md"
        );
        if !loaded_hooks.has_any_enabled_hooks_for(hooks::HookStage::Pre)
            && !loaded_hooks.has_any_enabled_hooks_for(hooks::HookStage::Post)
        {
            tracing::info!(
                "hooks are enabled but no enabled hook configs were found (user/project configs are disabled or missing)"
            );
        }
    }

    if loaded_hooks.has_any_enabled_hooks_for(hooks::HookStage::Pre) {
        hooks::run_hook_stage(
            &loaded_hooks,
            hooks::HookStage::Pre,
            &cfg.project_path,
            &cfg.out_dir,
            &output_path,
            None,
            None,
            Some("starting"),
            None,
        )?;
    }

    // Non-shared cache mode is not safe for concurrent writers. Take a coarse writer lock so
    // multiple batch/engine instances can coexist safely when they share a cache directory.
    let _cache_writer_lock = if cfg.shared_cache {
        None
    } else {
        Some(acquire_cache_writer_lock(
            &cfg.cache_dir,
            &cfg.project_path,
            &cfg.out_dir,
        )?)
    };

    let render_res: anyhow::Result<EngineReportV1> = (|| {
        for issue in aurastitch_pipeline::preflight::final_render_storage_issues(
            aurastitch_pipeline::preflight::FinalRenderStoragePaths {
                output_path: &output_path,
                cache_dir: Some(&cfg.cache_dir),
                scratch_dir: Some(&runtime_dir),
            },
            aurastitch_pipeline::preflight::estimate_output_bytes(&project),
        ) {
            match issue.severity {
                aurastitch_pipeline::preflight::PreflightSeverity::Error => {
                    anyhow::bail!("{} ({})", issue.message, issue.remediation);
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Warning => {
                    tracing::warn!(preflight_id=%issue.id, message=%issue.message, remediation=%issue.remediation, "engine preflight warning");
                }
                aurastitch_pipeline::preflight::PreflightSeverity::Info => {
                    tracing::info!(preflight_id=%issue.id, message=%issue.message, "engine preflight info");
                }
            }
        }

        let tiles_root = tiles_root(&runtime_dir);
        let ck_path = checkpoint_path(&runtime_dir);

        fn new_checkpoint(
            project_hash: &str,
            settings_hash: &str,
            w: u32,
            h: u32,
            tile_size: u32,
        ) -> RenderCheckpointV1 {
            RenderCheckpointV1 {
                version: 1,
                project_hash_sha256: project_hash.to_string(),
                settings_hash_sha256: settings_hash.to_string(),
                width: w,
                height: h,
                tile_size,
                completed_tiles: Vec::new(),
            }
        }

        fn create_store(
            tiles_root: &Path,
            w: u32,
            h: u32,
            tile_size: u32,
        ) -> anyhow::Result<DirTileStore> {
            Ok(DirTileStore::create(
                tiles_root.to_path_buf(),
                TileStoreMetaV1 {
                    version: 1,
                    width: w,
                    height: h,
                    tile_size,
                    format: PixelFormat::Rgb16,
                },
            )?)
        }

        fn completed_tiles_verified(
            store: &DirTileStore,
            tiles: &[(u32, u32)],
        ) -> BTreeSet<(u32, u32)> {
            let mut out = BTreeSet::new();
            let meta = store.meta();
            for (tx, ty) in tiles {
                let Ok(path) = store.tile_path(*tx, *ty) else {
                    continue;
                };
                let Ok(m) = std::fs::metadata(&path) else {
                    continue;
                };
                if !m.is_file() {
                    continue;
                }
                let Ok(expected) = meta.expected_tile_bytes(*tx, *ty) else {
                    continue;
                };
                if m.len() as usize != expected {
                    continue;
                }
                out.insert((*tx, *ty));
            }
            out
        }

        let mut completed: BTreeSet<(u32, u32)> = BTreeSet::new();
        let (checkpoint, store, _resumed) = if cfg.resume {
            if !ck_path.exists() || !tiles_root.exists() {
                tracing::warn!(
                "resume requested but missing state; starting fresh (checkpoint_exists={} tiles_exists={})",
                ck_path.exists(),
                tiles_root.exists()
            );
                // Engine-owned derived state: tiles_root is created and
                // written entirely by the engine under runtime_root (default
                // under the user's out_dir) and holds nothing but this
                // render's tile store. Raw remove is sanctioned here (see
                // aurastitch-paths' scope note); it never touches files the
                // engine did not create.
                let _ = std::fs::remove_dir_all(&tiles_root);
                let ck = new_checkpoint(&project_hash, &settings_hash, w, h, settings.tile_size);
                let store = create_store(&tiles_root, w, h, settings.tile_size)?;
                save_checkpoint(&ck_path, &ck)?;
                (ck, store, false)
            } else {
                match (|| -> anyhow::Result<(RenderCheckpointV1, DirTileStore)> {
                    let ck = load_checkpoint(&ck_path)?;
                    anyhow::ensure!(
                        ck.project_hash_sha256 == project_hash,
                        "project hash mismatch"
                    );
                    anyhow::ensure!(
                        ck.settings_hash_sha256 == settings_hash,
                        "settings hash mismatch"
                    );
                    anyhow::ensure!(ck.width == w && ck.height == h, "dimensions mismatch");
                    anyhow::ensure!(ck.tile_size == settings.tile_size, "tile size mismatch");
                    let store = DirTileStore::open(tiles_root.clone())?;
                    let m = store.meta();
                    anyhow::ensure!(
                        m.width == w && m.height == h,
                        "tile store dimensions mismatch"
                    );
                    anyhow::ensure!(
                        m.tile_size == settings.tile_size,
                        "tile store tile_size mismatch"
                    );
                    anyhow::ensure!(
                        m.format == PixelFormat::Rgb16,
                        "tile store pixel format mismatch"
                    );
                    Ok((ck, store))
                })() {
                    Ok((mut ck, store)) => {
                        completed = completed_tiles_verified(&store, &ck.completed_tiles);
                        if completed.len() != ck.completed_tiles.len() {
                            tracing::warn!(
                                "resume: dropping {} missing/corrupt tiles from checkpoint",
                                (ck.completed_tiles.len() - completed.len())
                            );
                        }
                        ck.completed_tiles = completed.iter().copied().collect();
                        // Persist the normalized checkpoint so a future resume doesn't re-drop.
                        let _ = save_checkpoint(&ck_path, &ck);
                        (ck, store, true)
                    }
                    Err(e) => {
                        tracing::warn!("resume requested but invalid state; starting fresh: {e:#}");
                        let _ = std::fs::remove_dir_all(&tiles_root);
                        let ck =
                            new_checkpoint(&project_hash, &settings_hash, w, h, settings.tile_size);
                        let store = create_store(&tiles_root, w, h, settings.tile_size)?;
                        save_checkpoint(&ck_path, &ck)?;
                        (ck, store, false)
                    }
                }
            }
        } else {
            // New run: clear previous tiles if present.
            let _ = std::fs::remove_dir_all(&tiles_root);
            let ck = new_checkpoint(&project_hash, &settings_hash, w, h, settings.tile_size);
            let store = create_store(&tiles_root, w, h, settings.tile_size)?;
            save_checkpoint(&ck_path, &ck)?;
            (ck, store, false)
        };

        let tile_size_for_progress = settings.tile_size.max(1);
        let grid_w = w.div_ceil(tile_size_for_progress);
        let grid_h = h.div_ceil(tile_size_for_progress);
        let total_tiles = grid_w.saturating_mul(grid_h);
        let completed_at_render_start = completed.len() as u32;

        let mut out = TileStoreOutputRgb16 {
            store,
            tile_size: settings.tile_size,
            checkpoint_path: ck_path.clone(),
            checkpoint: checkpoint.clone(),
            completed,
            checkpoint_every: cfg.checkpoint_every_tiles.max(1),
            tiles_written: 0,
            stop_after_tiles: cfg.stop_after_tiles,
            cancel: cancel.clone(),

            on_progress,
            total_tiles,
            render_started: None,
            completed_at_render_start,
            // Coarse overall progress budget:
            // - 0.00..0.10: load/init
            // - 0.10..0.60: compute artifacts
            // - 0.60..0.92: render tiles
            // - 0.92..1.00: assemble + finalize
            render_progress_base: 0.60,
            render_progress_span: 0.32,
        };

        out.emit("prepare", 0.10, None);

        let completed_snapshot = out.completed.clone();
        let tile_size = out.tile_size;
        let tile_filter = move |x0: u32, y0: u32, _tw: u32, _th: u32| {
            let (tx, ty) = tile_coords_for_xy(tile_size, x0, y0);
            !completed_snapshot.contains(&(tx, ty))
        };

        out.emit("compute_artifacts", 0.10, None);
        let mut pipeline = aurastitch_pipeline::Pipeline::new(cfg.cache_dir);
        if cfg.shared_cache {
            pipeline.cache.enable_shared_cache_mode();
        }
        pipeline.set_gpu_device_id(cfg.gpu_device_id.clone());
        let artifacts =
            pipeline.compute_final_artifacts(&cfg.project_path, &project, cfg.ba_backend)?;
        out.emit("compute_artifacts", 0.60, None);

        // Optional sequence drift report. Best-effort.
        if let Some(seq) = project.sequence.as_ref() {
            if seq.enabled {
                if let Some(lock) = seq.alignment_lock.as_ref() {
                    let created_at = now_rfc3339_utc();
                    match aurastitch_pipeline::sequence::compute_sequence_drift_report(
                        lock,
                        &artifacts.obs_schema,
                        &artifacts.ba,
                        Some(created_at),
                    ) {
                        Ok(rep) => {
                            let path = cfg.out_dir.join("drift_report.json");
                            if let Ok(bytes) = serde_json::to_vec_pretty(&rep) {
                                let _ = std::fs::write(&path, bytes);
                            }
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "sequence drift report failed; continuing");
                        }
                    }
                }
            }
        }

        let (blend, multiband_levels) = match artifacts.project.photometric.blend.as_str() {
            "feather" | "linear" => (
                aurastitch_core::final_render_quality::BlendMode::Feather,
                None,
            ),
            "gradient" => (
                aurastitch_core::final_render_quality::BlendMode::GradientSeam,
                None,
            ),
            _ => (
                aurastitch_core::final_render_quality::BlendMode::Multiband,
                artifacts.project.photometric.multiband_levels,
            ),
        };
        let seam_enable = match artifacts.project.photometric.seam.as_str() {
            "off" => aurastitch_core::final_render_quality::SeamEnable::Off,
            _ => aurastitch_core::final_render_quality::SeamEnable::On,
        };
        let color_policy = aurastitch_core::color::ColorPolicy::with_strings(
            "linear-srgb",
            {
                let ldr_req = artifacts.project.output.requested_ldr_profile();
                aurastitch_core::color::resolve_output_profile(
                    &ldr_req,
                    artifacts.project.output.format.as_str(),
                    aurastitch_core::color::OutputPixelKind::Ldr,
                )
                .resolved
            }
            .as_str(),
            artifacts.project.output.input_assume.as_str(),
        );

        let seam_mode = match artifacts.project.photometric.seam_mode.as_str() {
            "graphcut" => aurastitch_core::final_render_quality::SeamMode::GraphCut,
            _ => aurastitch_core::final_render_quality::SeamMode::Simple,
        };
        let mask_behavior = match artifacts.project.photometric.mask_behavior.as_str() {
            "seam_only" => aurastitch_core::final_render_quality::MaskBehavior::SeamOnly,
            _ => aurastitch_core::final_render_quality::MaskBehavior::Transparent,
        };

        let params = aurastitch_core::final_render_quality::QualityRenderParams {
            render_threads:
                aurastitch_core::final_render_quality::QualityRenderParams::default_render_threads(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            editor: artifacts.project.editor.clone(),
            masks: artifacts.masks.clone(),
            mask_behavior,
            tile_size: settings.tile_size,
            gpu: cfg.gpu,
            gpu_device_id: cfg.gpu_device_id.clone(),
            vram_cap_bytes: cfg.vram_cap_bytes,
            seam: seam_enable,
            seam_mode,
            seam_align: artifacts.project.photometric.seam_align,
            seam_level: artifacts.project.photometric.seam_level,
            seam_params: aurastitch_core::seam::SeamParams {
                priority_weight: artifacts.project.photometric.seam_priority_weight,
                smoothness_weight: artifacts.project.photometric.seam_smoothness_weight,
                levels: artifacts.project.photometric.seam_levels,
                mincut_band: artifacts.project.photometric.seam_mincut_band,
                precision_log2: artifacts.project.photometric.seam_precision,
                init: artifacts.project.photometric.seam_init,
                mask_seam_only: artifacts.project.photometric.mask_behavior == "seam_only",
            },
            priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.priority)
                    .collect(),
            ),
            // per-image Blend Priority: only the crossfade
            // (seam finding off) consults it.
            blend_priorities: Some(
                artifacts
                    .project
                    .images
                    .iter()
                    .map(|i| i.blend_priority)
                    .collect::<Vec<_>>(),
            ),
            blend,
            multiband_levels,
            feather_radius: artifacts.project.photometric.feather_radius,
            // ADR-0012: exposure fusion auto-enables on high-DR inputs — same
            // effective decision as every other render site (the SDK/daemon
            // path previously bypassed the auto half of the rule).
            exposure_fusion: aurastitch_core::photometric::high_dr::exposure_fusion_effective(
                artifacts.project.photometric.exposure_fusion,
                artifacts.project.photometric.exposure_fusion_auto,
                &artifacts.images,
            ),
            exposure_fusion_sigma: artifacts.project.photometric.exposure_fusion_sigma,
            exposure_fusion_algorithm: artifacts.project.photometric.exposure_fusion_algorithm,
            exposure_fusion_single: artifacts.project.fusion_single_effective(),
            zero_overlap: artifacts.project.photometric.zero_overlap,
            color_policy,
            view_transform: aurastitch_core::color::ViewTransform::None,
            localwarp: artifacts.localwarp.clone(),
            hole_fill: hole_fill_from_project(&artifacts.project.photometric),
            vignetting: artifacts.vignetting.clone(),
            viewpoint_plane_axis: artifacts
                .project
                .optimize
                .as_ref()
                .map(|o| o.viewpoint_plane_axis.clone())
                .unwrap_or_else(|| "z".to_string()),
            parallax: artifacts.project.parallax.clone(),
            patches: artifacts.project.patches.clone(),
            tonemap: match artifacts.project.photometric.hdr_workflow {
                aurastitch_core::hdr::HdrWorkflow::MergeToHdr => {
                    Some(artifacts.project.photometric.tonemap.clone())
                }
                aurastitch_core::hdr::HdrWorkflow::ExposureFusion
                | aurastitch_core::hdr::HdrWorkflow::None => None,
            },
            tonemap_mode: aurastitch_core::hdr::ToneMapApplicationMode::Full,
            // The engine renders Rgb16 tiles; 8-bit dithering happens later at
            // assemble_rgb8_from_tiles (u16→u8), not during the render.
            dither: aurastitch_core::dither::DitherMode::Off,
        };

        // Emit initial render progress (including resume state).
        out.render_started = Some(Instant::now());
        out.completed_at_render_start = out.completed.len() as u32;
        let done_tiles = out.completed.len() as u32;
        let total_tiles = out.total_tiles.max(1);
        let frac = (done_tiles as f32 / total_tiles as f32).clamp(0.0, 1.0);
        out.emit(
            "render_tiles",
            out.render_progress_base + frac * out.render_progress_span,
            None,
        );

        let result = aurastitch_core::final_render_quality::render_quality_to_output_rgb16_filtered(
            &artifacts.images,
            &artifacts.cameras,
            &params.editor,
            &artifacts.masks,
            &params,
            &mut out,
            Some(&artifacts.exposure),
            artifacts.seam.as_ref(),
            params.vignetting.as_ref(),
            &tile_filter,
        );

        let mut cancelled = false;
        let stopped_early = match result {
            Ok(()) => false,
            Err(aurastitch_core::Error::Cancelled) => {
                cancelled = true;
                true
            }
            Err(aurastitch_core::Error::StoppedEarly) => true,
            Err(e) => return Err(e.into()),
        };

        out.checkpoint.completed_tiles = out.completed.iter().copied().collect();
        save_checkpoint(&out.checkpoint_path, &out.checkpoint)?;

        if cancelled {
            out.emit("cancelled", out.render_progress_base, None);
        }

        out.emit("assemble_output", 0.92, None);

        let output_sha256 = if stopped_early {
            None
        } else {
            match settings.output_format.as_str() {
                "jpeg" => {
                    let (w, h, rgb) = assemble_rgb8_from_tiles(
                        tiles_root.clone(),
                        artifacts.project.output.dither,
                    )?;
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    if let Some(xmp) = xmp.as_deref() {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                            &output_path,
                            w,
                            h,
                            &rgb,
                            aurastitch_core::export::options::JpegOptions {
                                quality: 92,
                                ..Default::default()
                            },
                            xmp,
                        )?;
                    } else {
                        aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                            &output_path,
                            w,
                            h,
                            &rgb,
                            aurastitch_core::export::options::JpegOptions {
                                quality: 92,
                                ..Default::default()
                            },
                        )?;
                    }
                    Some(sha256_file_hex(&output_path)?)
                }
                "png" => {
                    let (w, h, rgb) = assemble_rgb8_from_tiles(
                        tiles_root.clone(),
                        artifacts.project.output.dither,
                    )?;
                    // XMP rides the same unified rule as the other engine
                    // arms (build_xmp_for_output); None keeps the historical
                    // bare PNG stream byte-identical.
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    write_rgb8_png_with_xmp(&output_path, w, h, &rgb, xmp.as_deref())?;
                    Some(sha256_file_hex(&output_path)?)
                }
                "jxl" => {
                    let (w, h, rgb) = assemble_rgb8_from_tiles(
                        tiles_root.clone(),
                        artifacts.project.output.dither,
                    )?;
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    aurastitch_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                        &output_path,
                        w,
                        h,
                        &rgb,
                        aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                        xmp.as_deref(),
                    )?;
                    Some(sha256_file_hex(&output_path)?)
                }
                "jp2" => {
                    let (w, h, rgb) = assemble_rgb8_from_tiles(
                        tiles_root.clone(),
                        artifacts.project.output.dither,
                    )?;
                    // XMP rides the same unified rule as the JXL/JPEG engine
                    // paths (build_xmp_for_output): spliced as a `uuid` box
                    // between jp2h and jp2c (the OpenJPEG encoder itself has
                    // no metadata-box API).
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    aurastitch_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
                        &output_path,
                        w,
                        h,
                        &rgb,
                        xmp.as_deref(),
                    )?;
                    Some(sha256_file_hex(&output_path)?)
                }
                "png16" => {
                    // 16-bit PNG (tiff16 naming precedent): the tile store's
                    // native rgb16 samples verbatim — no dither, no rescale.
                    // XMP gated like the 8-bit arm (core's `_with_icc_and_xmp`
                    // writer with no ICC keeps the stream byte-identical when
                    // the gate is unmet).
                    let (w, h, rgb16) = assemble_rgb16_from_tiles(tiles_root.clone())?;
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    aurastitch_core::export::formats::png::write_rgb16_png_with_icc_and_xmp(
                        &output_path,
                        w,
                        h,
                        &rgb16,
                        None,
                        xmp.as_deref(),
                    )?;
                    Some(sha256_file_hex(&output_path)?)
                }
                "jxl16" => {
                    // 16-bit JPEG XL (png16 naming precedent): native rgb16
                    // tile samples verbatim, XMP gated like the 8-bit JXL arm.
                    let (w, h, rgb16) = assemble_rgb16_from_tiles(tiles_root.clone())?;
                    let xmp = build_xmp_for_output(&artifacts.project, w, h);
                    aurastitch_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
                        &output_path,
                        w,
                        h,
                        &rgb16,
                        aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                        xmp.as_deref(),
                    )?;
                    Some(sha256_file_hex(&output_path)?)
                }
                "tiff16" => Some(assemble_tiff_from_tiles(
                    tiles_root.clone(),
                    &output_path,
                    cfg.tiff_opts,
                    Some(&artifacts.project),
                )?),
                other => anyhow::bail!("unexpected engine output format '{other}'"),
            }
        };
        // Source camera EXIF; the reported hash covers it.
        let output_sha256 =
            if !stopped_early && embed_output_exif(&artifacts.project, &output_path)? {
                Some(sha256_file_hex(&output_path)?)
            } else {
                output_sha256
            };

        // Optional blend planes: one
        // full-canvas RGBA 8-bit LZW TIFF per exposure group next to the
        // main output (`<stem>_exposure_<n>.tif`). Only runs when the project
        // enables `output.blend_planes` and the main output completed — off
        // = nothing extra is rendered or written. Reuses the artifacts the
        // main render already computed (same cached pipeline).
        if !stopped_early && project.output.blend_planes {
            let planes =
                aurastitch_pipeline::blend_planes::write_blend_planes(&artifacts, &output_path)
                    .with_context(|| {
                        format!("write blend planes next to {}", output_path.display())
                    })?;
            tracing::info!(
                planes = planes.plane_paths.len(),
                "engine: wrote blend planes next to {}",
                output_path.display()
            );
        }

        // Optional HDR blend planes: the
        // SAME `<stem>_exposure_<n>.tif` names as the LDR emission above in
        // scene-linear 32-bit-float radiance normalized by each group's
        // exposure scale. Off = nothing extra is rendered or written. With
        // `photometric.hdr_merge_using` set, the merged panorama REPLACES
        // the main output just written (desktop create parity — the planes
        // are intermediates): True HDR writes a scene-linear 32-bit-float
        // TIFF (IEEEFP/Deflate; the engine has no EXR writer, so this is the
        // desktop's non-EXR arm) and exposure fusion writes the tone-mapped
        // LDR result in the resolved output format. The standard render
        // above still ran (it feeds report.json's output_sha256 and the
        // job record); this overwrite is the documented cost of the
        // blend-then-merge arm, same as the desktop flow.
        if !stopped_early && project.output.hdr_blend_planes {
            let planes = aurastitch_pipeline::blend_planes::render_hdr_blend_planes(&artifacts)
                .with_context(|| "render HDR blend planes")?;
            let plane_paths = aurastitch_pipeline::blend_planes::write_rendered_hdr_blend_planes(
                &output_path,
                &planes,
            )
            .with_context(|| format!("write HDR blend planes next to {}", output_path.display()))?;
            tracing::info!(
                planes = plane_paths.len(),
                "engine: wrote HDR blend plane(s) (32-bit float radiance) next to {}",
                output_path.display()
            );
            if let Some(mode) = project.photometric.hdr_merge_using {
                let merged =
                    aurastitch_pipeline::blend_planes::merge_hdr_blend_planes(&planes, mode)
                        .with_context(|| "merge HDR blend planes")?;
                let (w, h) = artifacts.project.editor.output_size();
                let xmp = build_xmp_for_output(&artifacts.project, w, h);
                match merged {
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Radiance(radiance) => {
                        let radiance = radiance.into_raw();
                        aurastitch_core::export::formats::tiff::write_rgb32f_tiff_with_icc_and_xmp(
                            &output_path,
                            w,
                            h,
                            &radiance,
                            aurastitch_core::export::options::TiffOptions {
                                compression:
                                    aurastitch_core::export::options::TiffCompression::Deflate,
                                hdr_sample_format:
                                    aurastitch_core::export::options::HdrSampleFormat::Float32,
                                ..Default::default()
                            },
                            None,
                            xmp.as_deref(),
                        )?;
                        tracing::info!(
                            "engine: merged HDR panorama (true HDR) replaced the main output at {}",
                            output_path.display()
                        );
                    }
                    aurastitch_pipeline::blend_planes::MergedBlendPlanes::Ldr(fused) => {
                        write_engine_fused_ldr_output(
                            &output_path,
                            settings.output_format.as_str(),
                            &fused,
                            cfg.tiff_opts,
                            xmp.as_deref(),
                        )?;
                        tracing::info!(
                            "engine: exposure-fused panorama replaced the main output at {}",
                            output_path.display()
                        );
                    }
                }
            }
        }

        let finished_at = now_rfc3339_utc();
        let _elapsed = t_total.elapsed();
        let mut run_report = aurastitch_metrics::RunReport::new();
        run_report.started_at = Some(started_at.clone());
        run_report.finished_at = Some(finished_at.clone());
        if cfg.gpu {
            // Reflect the actual build: under workspace feature unification the
            // core gpu path may be compiled in even when only a sibling crate
            // enabled it, so ask cfg!, not a local assumption.
            let gpu_support_compiled = cfg!(feature = "gpu");
            let mut gpu_report = aurastitch_metrics::GpuRunReport::default();
            let mut ws = aurastitch_metrics::GpuWarpSamplingReport {
                requested: true,
                supported: gpu_support_compiled,
                enabled: gpu_support_compiled,
                used: false,
                requested_device_id: cfg.gpu_device_id.clone(),
                ..Default::default()
            };
            if !gpu_support_compiled {
                ws.fallback_reason = Some("gpu feature not enabled in this build".to_string());
            }
            gpu_report.warp_sampling = Some(ws);
            run_report.gpu = Some(gpu_report);
        }

        let report = EngineReportV1 {
            version: 1,
            project: cfg.project_path.display().to_string(),
            out_dir: cfg.out_dir.display().to_string(),
            output_path: output_path.display().to_string(),
            output_sha256,
            scratch_dir: cfg.scratch_dir.as_ref().map(|p| p.display().to_string()),
            tile_store_dir: Some(tiles_root.display().to_string()),
            render_stopped_early: stopped_early,
            cancelled,
            tiles_written: out.tiles_written,
            run_report: Some(run_report),
            memory_budget,
            started_at,
            finished_at,
        };
        aurastitch_project::project_fs::write_file_atomic(
            &cfg.out_dir.join("report.json"),
            &serde_json::to_vec_pretty(&report)?,
            false,
        )
        .with_context(|| format!("write {}", cfg.out_dir.join("report.json").display()))?;

        if stopped_early {
            return Err(if cancelled {
                EngineError::Cancelled {
                    tiles_written: out.tiles_written,
                }
            } else {
                EngineError::StoppedEarly {
                    tiles_written: out.tiles_written,
                }
            }
            .into());
        }

        out.emit("done", 1.0, None);

        Ok(report)
    })();

    if loaded_hooks.has_any_enabled_hooks_for(hooks::HookStage::Post) {
        let report_path = cfg.out_dir.join("report.json");
        let rep_path_opt = report_path.is_file().then_some(report_path.as_path());
        let (status, sha_opt, err_opt) = match &render_res {
            Ok(rep) => (
                "done",
                rep.output_sha256.as_deref().map(|s| s.to_string()),
                None,
            ),
            Err(e) => {
                let sha = if output_path.is_file() {
                    sha256_file_hex(&output_path).ok()
                } else {
                    None
                };
                ("failed", sha, Some(format!("{e:#}")))
            }
        };
        let post_res = hooks::run_hook_stage(
            &loaded_hooks,
            hooks::HookStage::Post,
            &cfg.project_path,
            &cfg.out_dir,
            &output_path,
            rep_path_opt,
            sha_opt.as_deref(),
            Some(status),
            err_opt.as_deref(),
        );
        match (&render_res, post_res) {
            (Ok(_), Ok(())) => {}
            (Ok(_), Err(e)) => return Err(e),
            (Err(_), Ok(())) => {}
            (Err(_), Err(e)) => {
                tracing::warn!("post-hook failed after engine error: {e:#}");
            }
        }
    }

    render_res
}

pub fn run_project(cfg: EngineRunConfig) -> anyhow::Result<EngineReportV1> {
    run_project_with_progress(cfg, None)
}

/// Export an output image from a tile store previously written by `aurastitch-engine`.
///
/// `out_dir` must contain the engine tile store directory (currently `.aurastitch-tiles-rgb16`).
///
/// Supported formats: `png`, `png16`, `jpeg`, `jxl`, `jxl16`, `jp2`, `tiff16`.
pub fn export_from_engine_out_dir_tiles_rgb16(
    out_dir: &Path,
    output_path: &Path,
    format: &str,
    tiff_opts: aurastitch_core::export::options::TiffOptions,
    project_for_xmp: Option<&aurastitch_project::AuraProjectV1>,
) -> anyhow::Result<String> {
    let fmt = normalize_engine_output_format(format)?;
    let tiles_root = tile_store_root_for_out_dir(out_dir);
    match fmt {
        "tiff16" => assemble_tiff_from_tiles(tiles_root, output_path, tiff_opts, project_for_xmp),
        "png" => {
            let dither = project_for_xmp.map(|p| p.output.dither).unwrap_or_default();
            let (w, h, rgb) = assemble_rgb8_from_tiles(tiles_root, dither)?;
            // XMP rides the same unified rule as the other engine arms;
            // None (no project, or gate unmet) keeps the bare PNG stream.
            let xmp = project_for_xmp.and_then(|p| build_xmp_for_output(p, w, h));
            write_rgb8_png_with_xmp(output_path, w, h, &rgb, xmp.as_deref())?;
            sha256_file_hex(output_path)
        }
        "png16" => {
            // 16-bit PNG: the tile store's native rgb16 samples verbatim
            // (no dither, no rescale) — the tiff16 route with a PNG writer.
            // XMP gated like the 8-bit arm.
            let (w, h, rgb16) = assemble_rgb16_from_tiles(tiles_root)?;
            let xmp = project_for_xmp.and_then(|p| build_xmp_for_output(p, w, h));
            aurastitch_core::export::formats::png::write_rgb16_png_with_icc_and_xmp(
                output_path,
                w,
                h,
                &rgb16,
                None,
                xmp.as_deref(),
            )?;
            sha256_file_hex(output_path)
        }
        "jxl" => {
            let dither = project_for_xmp.map(|p| p.output.dither).unwrap_or_default();
            let (w, h, rgb) = assemble_rgb8_from_tiles(tiles_root, dither)?;
            let xmp = project_for_xmp
                .and_then(|p| build_xmp_for_output(p, w, h))
                .unwrap_or_default();
            aurastitch_core::export::formats::jxl::write_rgb8_jxl_with_color_and_xmp(
                output_path,
                w,
                h,
                &rgb,
                aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                (!xmp.is_empty()).then_some(xmp.as_str()),
            )?;
            sha256_file_hex(output_path)
        }
        "jxl16" => {
            // 16-bit JPEG XL (png16 naming precedent): native rgb16 tile
            // samples verbatim, XMP gated like the 8-bit JXL arm. Requires
            // the optional jxl-encode feature; errors actionably without it.
            let (w, h, rgb16) = assemble_rgb16_from_tiles(tiles_root)?;
            let xmp = project_for_xmp
                .and_then(|p| build_xmp_for_output(p, w, h))
                .unwrap_or_default();
            aurastitch_core::export::formats::jxl::write_rgb16_jxl_with_color_and_xmp(
                output_path,
                w,
                h,
                &rgb16,
                aurastitch_core::export::formats::jxl::JxlColorSpec::Srgb,
                (!xmp.is_empty()).then_some(xmp.as_str()),
            )?;
            sha256_file_hex(output_path)
        }
        "jp2" => {
            let dither = project_for_xmp.map(|p| p.output.dither).unwrap_or_default();
            let (w, h, rgb) = assemble_rgb8_from_tiles(tiles_root, dither)?;
            // XMP rides the same unified rule as the JXL/JPEG paths above
            // (spliced as a `uuid` box between jp2h and jp2c).
            let xmp = project_for_xmp
                .and_then(|p| build_xmp_for_output(p, w, h))
                .unwrap_or_default();
            aurastitch_core::export::formats::jp2::write_rgb8_jp2_with_xmp(
                output_path,
                w,
                h,
                &rgb,
                (!xmp.is_empty()).then_some(xmp.as_str()),
            )?;
            sha256_file_hex(output_path)
        }
        "jpeg" => {
            let dither = project_for_xmp.map(|p| p.output.dither).unwrap_or_default();
            let (w, h, rgb) = assemble_rgb8_from_tiles(tiles_root, dither)?;
            let xmp = project_for_xmp
                .and_then(|p| build_xmp_for_output(p, w, h))
                .unwrap_or_default();
            if !xmp.is_empty() {
                aurastitch_core::export::formats::jpeg::write_rgb8_jpeg_with_xmp(
                    output_path,
                    w,
                    h,
                    &rgb,
                    aurastitch_core::export::options::JpegOptions {
                        quality: 92,
                        ..Default::default()
                    },
                    &xmp,
                )?;
            } else {
                aurastitch_core::export::formats::jpeg::write_rgb8_jpeg(
                    output_path,
                    w,
                    h,
                    &rgb,
                    aurastitch_core::export::options::JpegOptions {
                        quality: 92,
                        ..Default::default()
                    },
                )?;
            }
            sha256_file_hex(output_path)
        }
        other => anyhow::bail!("unexpected engine output format '{other}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Metadata flags: the export mapper honors the two
    /// additive flags; `None` (unset) keeps the historical embed-when-present
    /// behavior byte-identically.
    fn metadata_project(
        meta: aurastitch_project::ProjectMetadataV1,
    ) -> aurastitch_project::AuraProjectV1 {
        let mut project = aurastitch_project::samples::fixture_project(Vec::new());
        project.metadata = meta;
        project
    }

    #[test]
    fn output_metadata_flags_gate_gps_and_orientation_additively() {
        let base = aurastitch_project::ProjectMetadataV1 {
            gps: Some(aurastitch_project::GpsMetadataV1 {
                lat_deg: 41.0,
                lon_deg: 2.0,
                alt_m: Some(12.0),
            }),
            heading_deg: Some(128.0),
            pitch_deg: Some(-1.0),
            roll_deg: Some(0.5),
            ..Default::default()
        };

        // Default (all flags None): unchanged historical behavior.
        let out = core_output_metadata_from_project(&metadata_project(base.clone()));
        assert!(out.gps.is_some());
        assert_eq!(out.heading_deg, Some(128.0));

        // use_source_gps = false: GPS suppressed, orientation kept.
        let mut no_gps = base.clone();
        no_gps.use_source_gps = Some(false);
        let out = core_output_metadata_from_project(&metadata_project(no_gps));
        assert!(out.gps.is_none());
        assert_eq!(out.heading_deg, Some(128.0));

        // use_source_orientation = false: orientation suppressed, GPS kept.
        let mut no_orient = base;
        no_orient.use_source_orientation = Some(false);
        let out = core_output_metadata_from_project(&metadata_project(no_orient));
        assert!(out.gps.is_some());
        assert_eq!(out.heading_deg, None);
        assert_eq!(out.pitch_deg, None);
        assert_eq!(out.roll_deg, None);
    }

    fn write_tiny_project(project_dir: &Path) -> PathBuf {
        std::fs::create_dir_all(project_dir).unwrap();
        let img = image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 50, 10, 255]));
        img.save(project_dir.join("a.png")).unwrap();
        img.save(project_dir.join("b.png")).unwrap();

        let project = aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                aurastitch_project::ProjectImageV1 {
                    id: 0,
                    image: aurastitch_project::ImageRef {
                        path: PathBuf::from("a.png"),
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
                },
                aurastitch_project::ProjectImageV1 {
                    id: 1,
                    image: aurastitch_project::ImageRef {
                        path: PathBuf::from("b.png"),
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
                },
            ],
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
            control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
                aurastitch_core::control_points::ControlPointsV1 {
                    version: 1,
                    points: vec![aurastitch_core::control_points::ControlPoint {
                        id: None,
                        image_i: 0,
                        image_j: 1,
                        point_i: [16.0, 8.0],
                        point_j: [16.0, 8.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    }],
                },
            )),
            masks: std::collections::BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            color_management: Default::default(),
            output: aurastitch_project::OutputSettingsV1 {
                format: "tiff16".to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "separate".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: 64,
                output_height: 32,
                ..Default::default()
            },
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        let path = project_dir.join("project.json");
        project.save_json(&path).unwrap();
        path
    }

    #[test]
    fn resume_render_produces_identical_output() {
        let dir = tempfile::tempdir().unwrap();
        let project_dir = dir.path().join("job");
        std::fs::create_dir_all(&project_dir).unwrap();

        // Two-image project (project validation requires >= 2).
        let img = image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 50, 10, 255]));
        img.save(project_dir.join("a.png")).unwrap();
        img.save(project_dir.join("b.png")).unwrap();

        let project = aurastitch_project::AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images: vec![
                aurastitch_project::ProjectImageV1 {
                    id: 0,
                    image: aurastitch_project::ImageRef {
                        path: PathBuf::from("a.png"),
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
                },
                aurastitch_project::ProjectImageV1 {
                    id: 1,
                    image: aurastitch_project::ImageRef {
                        path: PathBuf::from("b.png"),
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
                },
            ],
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
            control_points: Some(aurastitch_core::control_points::ControlPoints::V1(
                aurastitch_core::control_points::ControlPointsV1 {
                    version: 1,
                    points: vec![aurastitch_core::control_points::ControlPoint {
                        id: None,
                        image_i: 0,
                        image_j: 1,
                        point_i: [16.0, 8.0],
                        point_j: [16.0, 8.0],
                        enabled: Some(true),
                        weight: Some(1.0),
                    }],
                },
            )),
            masks: std::collections::BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: aurastitch_project::PhotometricSettingsV1::default(),
            color_management: Default::default(),
            output: aurastitch_project::OutputSettingsV1 {
                format: "tiff16".to_string(),
                ldr_profile: None,
                hdr_profile: None,
                colorspace: "srgb".to_string(),
                input_assume: "srgb".to_string(),
                stereo_layout: "separate".to_string(),
                dither: Default::default(),

                blend_planes: false,
                hdr_blend_planes: false,
            },
            metadata: aurastitch_project::ProjectMetadataV1::default(),
            metadata_placement: aurastitch_project::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                output_width: 64,
                output_height: 32,
                ..Default::default()
            },
            parallax: Default::default(),
            editor_ui: aurastitch_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };
        project
            .save_json(&project_dir.join("project.json"))
            .unwrap();

        let out_full = dir.path().join("out_full");
        let cache = dir.path().join("cache");

        let cfg_full = EngineRunConfig {
            project_path: project_dir.join("project.json"),
            out_dir: out_full.clone(),
            cache_dir: cache.clone(),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 1,
            tile_size: 16,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        };
        let rep_full = run_project(cfg_full).unwrap();
        let full_hash = rep_full.output_sha256.clone().unwrap();

        let out_resume = dir.path().join("out_resume");
        let cfg_first = EngineRunConfig {
            project_path: project_dir.join("project.json"),
            out_dir: out_resume.clone(),
            cache_dir: cache.clone(),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 1,
            tile_size: 16,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: Some(2),
            hooks: EngineHookSettings::default(),
        };
        let _ = run_project(cfg_first);

        let cfg_resume = EngineRunConfig {
            project_path: project_dir.join("project.json"),
            out_dir: out_resume.clone(),
            cache_dir: cache,
            scratch_dir: None,
            shared_cache: false,
            resume: true,
            checkpoint_every_tiles: 1,
            tile_size: 16,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        };
        let rep_resume = run_project(cfg_resume).unwrap();
        let resume_hash = rep_resume.output_sha256.clone().unwrap();

        assert_eq!(resume_hash, full_hash);
    }

    #[test]
    fn run_project_reports_memory_budget_decision_when_cap_is_set() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(&dir.path().join("job"));
        let out_dir = dir.path().join("out");
        let cache_dir = dir.path().join("cache");

        let report = run_project(EngineRunConfig {
            project_path,
            out_dir,
            cache_dir,
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 1,
            tile_size: 64,
            ram_budget_bytes: Some(64 * 1024 * 1024),
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let budget = report.memory_budget.expect("expected memory budget info");
        assert_eq!(budget.cap_bytes, Some(64 * 1024 * 1024));
        assert!(budget.within_budget);
    }

    #[test]
    fn run_project_fails_fast_for_impossibly_low_ram_cap() {
        let dir = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(&dir.path().join("job"));
        let out_dir = dir.path().join("out");
        let cache_dir = dir.path().join("cache");

        let err = run_project(EngineRunConfig {
            project_path,
            out_dir,
            cache_dir,
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 1,
            tile_size: 64,
            ram_budget_bytes: Some(1024),
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap_err();

        assert!(format!("{err:#}").contains("RAM cap too low"));
    }

    #[test]
    fn export_from_tiles_round_trip_png() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let cache_dir = td.path().join("cache");
        let _ = run_project(EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir,
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 4,
            tile_size: 32,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let export_path = td.path().join("export.png");
        let project = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        let sha = export_from_engine_out_dir_tiles_rgb16(
            &out_dir,
            &export_path,
            "png",
            aurastitch_core::export::options::TiffOptions::default(),
            Some(&project),
        )
        .unwrap();
        assert!(!sha.is_empty());
        assert!(export_path.exists());
    }

    /// `png16` exports the tile store's native rgb16 samples verbatim (the
    /// tiff16 route with a PNG writer): the decode must be 16-bit.
    #[test]
    fn export_from_tiles_round_trip_png16() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let _ = run_project(EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir: td.path().join("cache"),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 4,
            tile_size: 32,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let export_path = td.path().join("export16.png");
        let project = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        let sha = export_from_engine_out_dir_tiles_rgb16(
            &out_dir,
            &export_path,
            "png16",
            aurastitch_core::export::options::TiffOptions::default(),
            Some(&project),
        )
        .unwrap();
        assert!(!sha.is_empty());
        let img = image::open(&export_path).unwrap();
        assert_eq!(
            img.color(),
            image::ColorType::Rgb16,
            "png16 must decode as 16-bit RGB"
        );
    }

    /// `jxl16` rides the optional jxl-encode feature: with the feature it
    /// writes a decodable 16-bit file, without it the error is the actionable
    /// rebuild message (never a silent empty file).
    #[test]
    fn export_from_tiles_round_trip_jxl16() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let _ = run_project(EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir: td.path().join("cache"),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 4,
            tile_size: 32,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let export_path = td.path().join("export16.jxl");
        let project = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        match export_from_engine_out_dir_tiles_rgb16(
            &out_dir,
            &export_path,
            "jxl16",
            aurastitch_core::export::options::TiffOptions::default(),
            Some(&project),
        ) {
            Ok(sha) => {
                assert!(!sha.is_empty());
                let img = aurastitch_core::input::load_image(&export_path).unwrap();
                assert!(matches!(
                    img,
                    image::DynamicImage::ImageRgb16(_) | image::DynamicImage::ImageRgba16(_)
                ));
            }
            Err(e) => {
                let msg = format!("{e:#}");
                assert!(msg.contains("jxl-encode"), "actionable message: {msg}");
                assert!(msg.contains("--features"), "actionable message: {msg}");
                assert!(!export_path.exists(), "no file must be left behind");
            }
        }
    }

    /// JP2 export embeds XMP under the same unified rule as the other engine
    /// formats (`build_xmp_for_output`: metadata-presence OR photosphere
    /// aspect): a spherical 2:1 project gains the `uuid` box even without
    /// metadata, a rectilinear project only when orientation/GPS metadata is
    /// present. The packet is searchable by its x:xmpmeta marker.
    #[test]
    fn export_from_tiles_jp2_embeds_xmp_when_metadata_present() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let _ = run_project(EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir: td.path().join("cache"),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 4,
            tile_size: 32,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let has_xmp = |fmt: &str, project: &aurastitch_project::AuraProjectV1| {
            let path = td.path().join(format!(
                "out-{fmt}-{}.jp2",
                project.metadata.heading_deg.is_some()
            ));
            export_from_engine_out_dir_tiles_rgb16(
                &out_dir,
                &path,
                fmt,
                aurastitch_core::export::options::TiffOptions::default(),
                Some(project),
            )
            .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let xmp = bytes.windows(9).any(|w| w == b"x:xmpmeta");
            if xmp {
                // Pixels must still decode through the production loader.
                let img = aurastitch_core::input::load_image(&path).unwrap();
                assert_eq!((img.width(), img.height()), (64, 32));
            }
            xmp
        };

        // Photosphere side of the rule: the tiny project is spherical 2:1
        // (64x32) with no metadata — XMP is embedded anyway.
        let bare = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        assert!(has_xmp("jp2", &bare), "photosphere 2:1 must embed XMP");

        // Metadata side, non-photosphere canvas: rectilinear with no
        // metadata stays bare (the legacy byte stream); adding orientation
        // metadata embeds the packet.
        let mut rect = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        rect.editor.projection = aurastitch_core::Projection::Rectilinear;
        assert!(
            !has_xmp("jp2", &rect),
            "metadata-less rectilinear output must keep the bare JP2 stream"
        );
        rect.metadata.heading_deg = Some(90.0);
        assert!(has_xmp("jp2", &rect), "metadata presence must embed XMP");

        // Same rule on the 16-bit JXL route (feature-off builds take the
        // actionable writer error instead, which the jxl16 test covers).
        let jxl_bare = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        match export_from_engine_out_dir_tiles_rgb16(
            &out_dir,
            &td.path().join("xmp.jxl"),
            "jxl",
            aurastitch_core::export::options::TiffOptions::default(),
            Some(&jxl_bare),
        ) {
            Ok(_) => {
                let bytes = std::fs::read(td.path().join("xmp.jxl")).unwrap();
                assert!(
                    bytes.windows(9).any(|w| w == b"x:xmpmeta"),
                    "jxl photosphere 2:1 must embed XMP too"
                );
            }
            Err(e) => {
                let msg = format!("{e:#}");
                assert!(msg.contains("jxl-encode"), "actionable message: {msg}");
            }
        }
    }

    /// PNG export embeds XMP under the same unified rule as the other engine
    /// formats (`build_xmp_for_output`): a spherical 2:1 project gains the
    /// iTXt packet even without metadata, a rectilinear metadata-less project
    /// stays byte-identical to the historical bare RGB8 stream (ADR-0028
    /// follow-up). The 3-channel RGB color type is preserved even when the
    /// packet is embedded.
    #[test]
    fn export_from_tiles_png_png16_embed_xmp_when_metadata_present() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let _ = run_project(EngineRunConfig {
            project_path: project_path.clone(),
            out_dir: out_dir.clone(),
            cache_dir: td.path().join("cache"),
            scratch_dir: None,
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 4,
            tile_size: 32,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        let xmp_packet =
            |bytes: &[u8]| aurastitch_core::export::metadata::png_extract_xmp_itxt(bytes).unwrap();

        // Photosphere side of the rule: the tiny project is spherical 2:1
        // (64x32) with no metadata — both PNG depths embed XMP anyway, the
        // 8-bit stream keeps its RGB (not RGBA) color type, and the pixels
        // still decode through the production loader.
        let bare = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        for fmt in ["png", "png16"] {
            let path = td.path().join(format!("bare-{fmt}.png"));
            export_from_engine_out_dir_tiles_rgb16(
                &out_dir,
                &path,
                fmt,
                aurastitch_core::export::options::TiffOptions::default(),
                Some(&bare),
            )
            .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let packet = xmp_packet(&bytes).expect("photosphere 2:1 must embed the XMP iTXt");
            assert!(packet.contains("x:xmpmeta"), "packet must be real XMP");
            let img = aurastitch_core::input::load_image(&path).unwrap();
            assert_eq!((img.width(), img.height()), (64, 32));
            if fmt == "png" {
                assert_eq!(
                    img.color(),
                    image::ColorType::Rgb8,
                    "embedded XMP must not flip the RGB8 color type"
                );
            }
        }

        // Byte-identity pin: a metadata-less rectilinear project must produce
        // the exact bare stream (no iTXt), byte-equal to the no-project
        // export route.
        let mut rect = aurastitch_project::AuraProjectV1::load_json(&project_path).unwrap();
        rect.editor.projection = aurastitch_core::Projection::Rectilinear;
        for fmt in ["png", "png16"] {
            let with_project = td.path().join(format!("bare-rect-{fmt}.png"));
            export_from_engine_out_dir_tiles_rgb16(
                &out_dir,
                &with_project,
                fmt,
                aurastitch_core::export::options::TiffOptions::default(),
                Some(&rect),
            )
            .unwrap();
            let no_project = td.path().join(format!("bare-noproject-{fmt}.png"));
            export_from_engine_out_dir_tiles_rgb16(
                &out_dir,
                &no_project,
                fmt,
                aurastitch_core::export::options::TiffOptions::default(),
                None,
            )
            .unwrap();
            let bytes = std::fs::read(&with_project).unwrap();
            assert!(
                xmp_packet(&bytes).is_none(),
                "metadata-less rectilinear output must keep the bare PNG stream"
            );
            assert_eq!(
                std::fs::read(&no_project).unwrap(),
                bytes,
                "gate-unmet export must stay byte-identical to the plain writer"
            );
        }

        // Metadata side, non-photosphere canvas: orientation metadata embeds
        // the packet, pixels still decode.
        rect.metadata.heading_deg = Some(90.0);
        for fmt in ["png", "png16"] {
            let path = td.path().join(format!("meta-{fmt}.png"));
            export_from_engine_out_dir_tiles_rgb16(
                &out_dir,
                &path,
                fmt,
                aurastitch_core::export::options::TiffOptions::default(),
                Some(&rect),
            )
            .unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let packet = xmp_packet(&bytes).expect("metadata presence must embed XMP");
            assert!(packet.contains("x:xmpmeta"));
            let img = aurastitch_core::input::load_image(&path).unwrap();
            assert_eq!((img.width(), img.height()), (64, 32));
        }
    }

    /// The 8-bit engine PNG writer: `None` reproduces the inline Rgb8
    /// encoder byte-for-byte; `Some` splices exactly one standard XMP iTXt.
    #[test]
    fn write_rgb8_png_with_xmp_is_byte_identical_without_a_packet() {
        let dir = tempfile::tempdir().unwrap();
        let w = 5u32;
        let h = 3u32;
        let rgb: Vec<u8> = (0..(w * h * 3) as usize)
            .map(|i| (i * 7 % 251) as u8)
            .collect();

        let plain = dir.path().join("plain.png");
        write_rgb8_png_with_xmp(&plain, w, h, &rgb, None).unwrap();

        // Reference: the historical inline encoder.
        use image::ImageEncoder as _;
        let mut expected = Vec::new();
        {
            let enc = image::codecs::png::PngEncoder::new(&mut expected);
            enc.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .unwrap();
        }
        assert_eq!(
            std::fs::read(&plain).unwrap(),
            expected,
            "no-packet output must be byte-identical to the historical encoder"
        );

        let with_xmp = dir.path().join("with-xmp.png");
        write_rgb8_png_with_xmp(&with_xmp, w, h, &rgb, Some("<x:xmpmeta/>")).unwrap();
        let packet = aurastitch_core::export::metadata::png_extract_xmp_itxt(
            &std::fs::read(&with_xmp).unwrap(),
        )
        .unwrap();
        assert_eq!(packet.as_deref(), Some("<x:xmpmeta/>"));
        // Pixels unchanged: strip the iTXt and compare against the plain file
        // would need a chunk rewriter, so decode instead.
        let img = image::open(&with_xmp).unwrap();
        assert_eq!((img.width(), img.height()), (w, h));
        assert_eq!(img.color(), image::ColorType::Rgb8);
    }

    #[test]
    fn custom_scratch_dir_is_reported_and_used_for_tile_store() {
        let td = tempfile::tempdir().unwrap();
        let project_path = write_tiny_project(td.path());
        let out_dir = td.path().join("out");
        let cache_dir = td.path().join("cache");
        let scratch_dir = td.path().join("scratch-root");

        let report = run_project(EngineRunConfig {
            project_path,
            out_dir: out_dir.clone(),
            cache_dir,
            scratch_dir: Some(scratch_dir.clone()),
            shared_cache: false,
            resume: false,
            checkpoint_every_tiles: 2,
            tile_size: 16,
            ram_budget_bytes: None,
            gpu: false,
            gpu_device_id: None,
            vram_cap_bytes: None,
            tiff_opts: aurastitch_core::export::options::TiffOptions::default(),
            ba_backend: aurastitch_core::ba_backend::BaBackend::Noop,
            stop_after_tiles: None,
            hooks: EngineHookSettings::default(),
        })
        .unwrap();

        assert_eq!(
            report.scratch_dir.as_deref(),
            Some(scratch_dir.to_str().unwrap())
        );
        assert!(scratch_dir.join(".aurastitch-tiles-rgb16").is_dir());
        assert!(scratch_dir.join("render_state.json").is_file());
        assert_eq!(
            report.tile_store_dir.as_deref(),
            Some(
                scratch_dir
                    .join(".aurastitch-tiles-rgb16")
                    .to_str()
                    .unwrap()
            )
        );
        assert!(out_dir.join("report.json").is_file());
    }

    #[test]
    fn cache_writer_lock_blocks_concurrent_non_shared_writers() {
        let td = tempfile::tempdir().unwrap();
        let cache_dir = td.path().join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();

        std::env::set_var("AURASTITCH_CACHE_LOCK_TIMEOUT_MS", "30");
        let lock_path = cache_writer_lock_path(&cache_dir);
        std::fs::write(&lock_path, "abandoned owner").unwrap();

        let lock_1 = acquire_cache_writer_lock(&cache_dir, Path::new("p.json"), Path::new("out"))
            .expect("first lock should succeed");

        let err = acquire_cache_writer_lock(&cache_dir, Path::new("p2.json"), Path::new("out2"))
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("E_CACHE_LOCKED"));
        assert!(msg.contains(".aurastitch-cache-writer.lock"));

        drop(lock_1);
        assert!(lock_path.exists(), "the lock inode must remain stable");
        let _lock_2 =
            acquire_cache_writer_lock(&cache_dir, Path::new("p3.json"), Path::new("out3"))
                .expect("lock should be releasable");
    }
}
