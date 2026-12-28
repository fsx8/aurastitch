#![forbid(unsafe_code)]
use anyhow::Context as _;
use clap::{Parser, Subcommand, ValueEnum};
use image::GenericImageView as _;
use panobella_diagnostics as diag;
use panobella_pipeline::PipelineRunStats;
use panobella_roundtrip as roundtrip;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub(crate) struct ExitCodeError {
    code: u8,
    message: String,
}

impl ExitCodeError {
    pub(crate) fn new(code: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub(crate) fn load_project_for_cli(
    path: &Path,
) -> anyhow::Result<panobella_project::PanobellaProjectV1> {
    panobella_project::PanobellaProjectV1::load_json(path)
        .map_err(|e| ExitCodeError::new(10, format!("project load failed: {e:#}")))
        .map_err(anyhow::Error::new)
}

#[cfg(test)]
mod compat_matrix;
mod output_metadata_cli;
mod review_bundle;
mod stereo_export;
mod validate_cli;
mod video;

mod align_cmd;
mod args;
mod batch_cmd;
mod export_cmd;
mod interop_cmd;
mod lens_cmd;
mod output_write;
mod project_cmd;
mod stitch_cmd;
mod support_bundle_cmd;
mod tools_cmd;
mod util;
mod video_cmd;
mod view_cmd;
mod web_export;
use align_cmd::*;
use args::*;
use batch_cmd::*;
use export_cmd::*;
use interop_cmd::*;
use lens_cmd::*;
use output_write::*;
use project_cmd::*;
use stitch_cmd::*;
use support_bundle_cmd::*;
use tools_cmd::*;
use util::*;
use video_cmd::*;
use view_cmd::*;
use web_export::*;

static LOG_CAPTURE: OnceLock<Arc<Mutex<LogRing>>> = OnceLock::new();

#[derive(Debug, Default)]
struct LogRing {
    lines: VecDeque<String>,
    partial: String,
    max_lines: usize,
}

impl LogRing {
    fn new(max_lines: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            partial: String::new(),
            max_lines,
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let s = String::from_utf8_lossy(bytes);
        self.partial.push_str(&s);
        while let Some(pos) = self.partial.find('\n') {
            let line = self.partial[..pos].to_string();
            self.partial.drain(..=pos);
            self.lines.push_back(line);
            while self.lines.len() > self.max_lines.max(1) {
                self.lines.pop_front();
            }
        }
        if self.partial.len() > 64 * 1024 {
            let keep = 64 * 1024;
            let start = self.partial.len().saturating_sub(keep);
            self.partial = self.partial[start..].to_string();
        }
    }

    fn to_string_lossy(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(l);
            out.push('\n');
        }
        out.push_str(&self.partial);
        out
    }
}

#[derive(Clone)]
struct TeeMakeWriter {
    ring: Arc<Mutex<LogRing>>,
}

struct TeeWriter {
    ring: Arc<Mutex<LogRing>>,
}

impl std::io::Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if let Ok(mut r) = self.ring.lock() {
            r.push_bytes(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            ring: self.ring.clone(),
        }
    }
}

fn captured_logs_text() -> Option<String> {
    let ring = LOG_CAPTURE.get()?.clone();
    let guard = ring.lock().ok()?;
    Some(guard.to_string_lossy())
}

/// The `--lens-kind` / `--lens-circle` / `--lens-fov-deg` flag bundle, shared
/// by `align` and `stitch`.
#[derive(Debug, Clone, Default, PartialEq)]
struct LensModelFlagArgs {
    lens_kind: Option<String>,
    lens_circle: Option<String>,
    lens_fov_deg: Option<f64>,
}

impl LensModelFlagArgs {
    fn is_unset(&self) -> bool {
        self.lens_kind.is_none() && self.lens_circle.is_none() && self.lens_fov_deg.is_none()
    }
}

/// Stack of the thread that runs the command. Windows gives the main thread
/// 1 MB, too little for the argument parser in unoptimized builds; macOS and
/// Linux give it 8 MB.
const MAIN_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() -> std::process::ExitCode {
    let command = std::thread::Builder::new()
        .name("main".to_string())
        .stack_size(MAIN_STACK_BYTES)
        .spawn(run)
        .expect("start the command thread");
    // The panic hook has already reported a panic; keep its usual exit code.
    command
        .join()
        .unwrap_or_else(|_| std::process::ExitCode::from(101))
}

fn run() -> std::process::ExitCode {
    let cli = Cli::parse();
    init_tracing(&cli.log_format);
    match real_main(cli) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            let code: u8 = e
                .downcast_ref::<ExitCodeError>()
                .map(|ec| ec.code)
                .unwrap_or(1);
            let info = diag::diagnose_anyhow(&e, Some("cli"));
            tracing::error!(
                error_code = %info.code,
                stage = %info.stage.clone().unwrap_or_else(|| "unknown".to_string()),
                identifiers = ?info.identifiers,
                message = %info.message,
                "operation failed"
            );
            eprintln!("{}", info.format_user_message());
            std::process::ExitCode::from(code)
        }
    }
}

/// Global options resolved once in `real_main` and passed to the commands
/// that render.
#[derive(Clone, Copy)]
pub(crate) struct GlobalOpts {
    pub(crate) gpu_on: bool,
    pub(crate) vram_cap_bytes_global: Option<u64>,
    pub(crate) metrics_on: bool,
}

fn real_main(cli: Cli) -> anyhow::Result<()> {
    let Cli {
        command,
        stitch,
        log_format: _,
        metrics_collection,
    } = cli;
    // Fail fast on a bad --blend before any spend: a typo must not silently
    // render as multiband (every downstream match has a `_ => Multiband`
    // arm) and get persisted via --write-project with no signal. Both entry
    // paths (the flagless root flow via run_stitch and the `stitch`
    // subcommand) consume the flattened StitchArgs, so one check covers both.
    if !matches!(
        stitch.blend.as_str(),
        "feather" | "linear" | "multiband" | "gradient"
    ) {
        anyhow::bail!(
            "unsupported --blend {} (supported: feather, linear, multiband, gradient)",
            stitch.blend
        );
    }
    let (gpu_on, gpu_device_id) = parse_gpu_selection(&stitch.gpu)?;
    if let Some(device_id) = gpu_device_id.as_ref() {
        std::env::set_var("PANOBELLA_GPU_DEVICE_ID", device_id);
    } else {
        std::env::remove_var("PANOBELLA_GPU_DEVICE_ID");
    }
    let vram_cap_bytes_global = stitch.vram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024));
    let metrics_on = metrics_collection == MetricsCollectionMode::On;
    let globals = GlobalOpts {
        gpu_on,
        vram_cap_bytes_global,
        metrics_on,
    };

    if let Some(cmd) = command {
        match cmd {
            cmd @ Command::Cache { .. } => return cmd_cache(cmd, globals),

            Command::Metrics { command } => match command {
                MetricsCommand::Compare {
                    baseline,
                    candidate,
                } => {
                    let a: panobella_metrics::RunReport =
                        serde_json::from_slice(&std::fs::read(&baseline)?)
                            .map_err(|e| anyhow::anyhow!("parse {}: {e}", baseline.display()))?;
                    let b: panobella_metrics::RunReport =
                        serde_json::from_slice(&std::fs::read(&candidate)?)
                            .map_err(|e| anyhow::anyhow!("parse {}: {e}", candidate.display()))?;
                    let cmp = panobella_metrics::compare_runs(&a, &b);
                    println!("{}", serde_json::to_string_pretty(&cmp)?);
                    return Ok(());
                }
            },

            cmd @ Command::Config { .. } => return cmd_config(cmd),
            cmd @ Command::Template { .. } => return cmd_template(cmd),
            cmd @ Command::Recipe { .. } => return cmd_recipe(cmd),

            cmd @ Command::LensProfile { .. } => return cmd_lens_profile(cmd),
            cmd @ Command::CameraDb { .. } => return cmd_camera_db(cmd),
            cmd @ Command::LensDb { .. } => return cmd_lens_db(cmd),
            cmd @ Command::Sample { .. } => return cmd_sample(cmd),
            cmd @ Command::SupportBundle { .. } => return cmd_support_bundle(cmd, globals),

            Command::Validate(args) => {
                validate_cli::run_validate(args)?;
                return Ok(());
            }

            cmd @ Command::Review { .. } => return cmd_review(cmd),

            cmd @ Command::Project { .. } => return cmd_project(cmd, globals),

            cmd @ Command::ExternalTools { .. } => return cmd_external_tools(cmd),

            cmd @ Command::Hooks { .. } => return cmd_hooks(cmd),

            cmd @ Command::Open(..) => return cmd_open(cmd),

            cmd @ Command::Metadata { .. } => return cmd_metadata(cmd),

            Command::OutputMetadata { command } => {
                output_metadata_cli::run_output_metadata(command)?;
                return Ok(());
            }

            cmd @ Command::ExportPto { .. } => return cmd_export_pto(cmd),
            cmd @ Command::ExportPtgui { .. } => return cmd_export_ptgui(cmd),

            cmd @ Command::ImportPto { .. } => return cmd_import_pto(cmd),

            cmd @ Command::ImportPtGuiPoses { .. } => return cmd_import_pt_gui_poses(cmd),

            cmd @ Command::Export { .. } => return cmd_export(cmd, globals),

            cmd @ Command::Stitch { .. } => return cmd_stitch(cmd, globals),
            cmd @ Command::ExportLayers { .. } => return cmd_export_layers(cmd, globals),

            cmd @ Command::LayersReimport { .. } => return cmd_layers_reimport(cmd),

            cmd @ Command::HandoffReimport { .. } => return cmd_handoff_reimport(cmd),

            Command::LayersBridgePhotoshop { layers_dir, out } => {
                let manifest =
                    roundtrip::layers_bridge_photoshop::read_layers_manifest(&layers_dir)?;
                let jsx = roundtrip::layers_bridge_photoshop::photoshop_bridge_jsx_v1(&manifest)?;
                let out_path = out.unwrap_or_else(|| {
                    roundtrip::layers_bridge_photoshop::default_bridge_out_path(&layers_dir)
                });
                std::fs::write(&out_path, jsx.as_bytes())
                    .with_context(|| format!("write {}", out_path.display()))?;
                let report = serde_json::json!({
                    "version": 1,
                    "layers_dir": layers_dir.display().to_string(),
                    "out": out_path.display().to_string(),
                });
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }

            cmd @ Command::LayersOpen { .. } => return cmd_layers_open(cmd),
            cmd @ Command::Export360 { .. } => return cmd_export360(cmd, globals),
            cmd @ Command::QtvrConvert { .. } => return cmd_qtvr_convert(cmd),
            Command::Batch(args) => {
                run_batch_dispatch(args, gpu_on, vram_cap_bytes_global)?;
                return Ok(());
            }
            Command::Video(vargs) => {
                match vargs.command {
                    VideoCommand::Ingest(a) => run_video_ingest(a)?,
                    VideoCommand::Stitch(a) => run_video_stitch(a, vram_cap_bytes_global)?,
                    VideoCommand::Encode(a) => run_video_encode(a)?,
                }
                return Ok(());
            }
            Command::Headless(args) => {
                run_headless(args, gpu_on, vram_cap_bytes_global)?;
                return Ok(());
            }
            Command::Pto { input, fields } => {
                run_pto_inspect(&input, fields)?;
                return Ok(());
            }
            Command::ExportWeb(args) => {
                run_export_web(args, gpu_on, metrics_on, vram_cap_bytes_global)?;
                return Ok(());
            }
            Command::ExportTour(args) => {
                run_export_tour(args, gpu_on, metrics_on, vram_cap_bytes_global)?;
                return Ok(());
            }
            Command::ExtractView(args) => {
                run_extract_view(args)?;
                return Ok(());
            }
            Command::Defish(args) => {
                run_defish(args)?;
                return Ok(());
            }
            cmd @ Command::Align { .. } => return cmd_align(cmd),
            Command::Reconstruct360 {
                input,
                output,
                width,
                height,
            } => {
                use panobella_core::three60::*;

                let detected = detect_cube_faces(&input);
                let mut by_face: std::collections::HashMap<CubeFace, PathBuf> =
                    std::collections::HashMap::new();
                let mut duplicates: Vec<&'static str> = Vec::new();
                for (face, path) in detected {
                    if by_face.insert(face, path).is_some() {
                        duplicates.push(face.name());
                    }
                }
                if !duplicates.is_empty() {
                    duplicates.sort();
                    duplicates.dedup();
                    anyhow::bail!("Duplicate cube faces detected: {:?}", duplicates);
                }

                let missing: Vec<_> = CubeFace::all()
                    .iter()
                    .filter(|f| !by_face.contains_key(f))
                    .map(|f| f.name())
                    .collect();
                if !missing.is_empty() {
                    anyhow::bail!("Missing cube faces: {:?}", missing);
                }

                let mut faces = Vec::new();
                let mut max_face_size = 0;
                for face in CubeFace::all() {
                    let path = by_face
                        .get(&face)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("missing cube face {}", face.name()))?;
                    let img = image::open(&path)
                        .map_err(|e| anyhow::anyhow!("failed to open {}: {e}", path.display()))?
                        .to_rgba8();
                    max_face_size = max_face_size.max(img.width()).max(img.height());
                    faces.push((face, img));
                }

                let out_w = width.unwrap_or(max_face_size * 4);
                let out_h = height.unwrap_or(max_face_size * 2);

                tracing::info!(
                    "Reconstructing {}x{} equirectangular from cube faces...",
                    out_w,
                    out_h
                );
                let reconstructed = cube_faces_to_equirect(&faces, out_w, out_h);
                reconstructed.save(&output)?;
                tracing::info!("Saved reconstructed panorama to {}", output.display());
                return Ok(());
            }
            Command::NadirPatch {
                project,
                output,
                size,
            } => {
                use panobella_core::three60::*;
                let mut p = panobella_project::PanobellaProjectV1::load_json(&project)?;
                let (pw, ph) = (p.editor.output_width, p.editor.output_height);
                let patch = create_nadir_patch(pw, ph, size);
                p.patches.push(patch);

                let out_path = output.unwrap_or(project);
                p.save_json(&out_path)?;
                tracing::info!("Added nadir patch to {}", out_path.display());
                return Ok(());
            }
            cmd @ Command::ExportBottomFace { .. } => return cmd_export_bottom_face(cmd, globals),
            cmd @ Command::Cleanup { .. } => return cmd_cleanup(cmd, globals),
        }
    }

    run_stitch(stitch, metrics_on)
}

#[cfg(test)]
mod tests;
