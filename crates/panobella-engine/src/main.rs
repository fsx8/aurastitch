use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(name = "panobella-engine")]
#[command(about = "Headless engine runner")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)] // clap subcommand enum, built once at startup
enum Command {
    /// Run a single project with optional resume/checkpointing.
    Run {
        /// Project JSON path.
        #[arg(long)]
        project: PathBuf,

        /// Output directory.
        #[arg(long)]
        out_dir: PathBuf,

        /// Cache directory (default: <out_dir>/.panobella-cache).
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// Scratch/runtime directory for tiles + checkpoints (default: <out_dir>).
        #[arg(long)]
        scratch_dir: Option<PathBuf>,

        /// Shared cache mode (integrity-first; safe for concurrent writers).
        #[arg(long, default_value_t = false)]
        shared_cache: bool,

        /// Resume from `render_state.json` and existing tiles.
        #[arg(long, default_value_t = false)]
        resume: bool,

        /// Checkpoint every N tiles (default: 32).
        #[arg(long, default_value_t = 32)]
        checkpoint_every_tiles: u32,

        /// Render tile size (default: 512).
        #[arg(long, default_value_t = 512)]
        tile_size: u32,

        /// Hard RAM cap in MB for render working set.
        #[arg(long)]
        ram_cap_mb: Option<u64>,

        /// Hard VRAM cap in MB for GPU stages (warp sampling).
        #[arg(long)]
        vram_cap_mb: Option<u64>,

        /// GPU acceleration for warp sampling: off|prefer (alias: on) (default: off).
        #[arg(long, default_value = "off")]
        gpu: String,

        /// TIFF compression: zip|deflate|lzw|none|jxl (default: zip).
        #[arg(long, default_value = "zip")]
        compression: String,

        /// BigTIFF: auto|on|off (default: auto).
        #[arg(long, default_value = "auto")]
        bigtiff: String,

        /// BA backend: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Testing hook: stop after writing N tiles.
        #[arg(long)]
        stop_after_tiles: Option<u32>,
    },

    /// Run a local engine daemon (JSON-RPC over TCP, newline-delimited JSON).
    Daemon {
        /// Bind address (default: 127.0.0.1:9876).
        #[arg(long, default_value = "127.0.0.1:9876")]
        bind: String,
    },
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Run {
            project,
            out_dir,
            cache_dir,
            scratch_dir,
            shared_cache,
            resume,
            checkpoint_every_tiles,
            tile_size,
            ram_cap_mb,
            vram_cap_mb,
            gpu,
            compression,
            bigtiff,
            ba_backend,
            stop_after_tiles,
        } => {
            let cache_dir = cache_dir.unwrap_or_else(|| out_dir.join(".panobella-cache"));
            let tiff_opts = panobella_core::export::options::TiffOptions {
                bigtiff: panobella_engine::parse::bigtiff(&bigtiff)?,
                compression: panobella_engine::parse::tiff_compression(&compression)?,
                hdr_sample_format: panobella_core::export::options::HdrSampleFormat::Float32,
                dng_f16_baseline_exposure_shift: None,
            };
            let ba_backend = panobella_engine::parse::ba_backend(&ba_backend)?;
            let (gpu, gpu_device_id) = panobella_engine::parse::gpu_selection(&gpu)?;

            let cfg = panobella_engine::EngineRunConfig {
                project_path: project,
                out_dir,
                cache_dir,
                scratch_dir,
                shared_cache,
                resume,
                checkpoint_every_tiles,
                tile_size,
                ram_budget_bytes: ram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
                gpu,
                gpu_device_id,
                vram_cap_bytes: vram_cap_mb.map(|mb| mb.saturating_mul(1024 * 1024)),
                tiff_opts,
                ba_backend,
                stop_after_tiles,
                hooks: panobella_engine::EngineHookSettings::default(),
            };
            panobella_engine::run_project(cfg)?;
            Ok(())
        }

        Command::Daemon { bind } => {
            let bind_addr = bind
                .parse()
                .map_err(|e| anyhow::anyhow!("invalid --bind '{}': {e}", bind))?;
            tracing::info!(bind = %bind, "starting engine daemon");
            panobella_engine::daemon::serve(panobella_engine::daemon::EngineDaemonConfig {
                bind: bind_addr,
            })?;
            Ok(())
        }
    }
}
