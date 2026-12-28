//! Real-photo corpus gate: "existing successful stitches must keep stitching,
//! and must not get slower".
//!
//! The corpus lives at `<repo>/corpus/` (override: `AURASTITCH_CORPUS`). Only
//! `corpus/manifest.json`, the per-case `project.aurastitch.json` files and the
//! per-machine timing baselines under `corpus/timings/` are committed; the
//! photos, reference renders, golden renders and run outputs are local payload
//! (see `corpus/README.md`).
//!
//! Per case, `run` checks three things against the accepted state:
//! 1. **align** — a fresh `align` from the source frames connects every image,
//!    keeps the mean reprojection near the golden one, and reproduces the
//!    golden camera solution (pairwise relative rotations, focal);
//! 2. **render** — `export` of the case project (golden camera solution)
//!    reproduces the golden render (same size, SSIM, mean/large pixel diffs);
//! 3. **speed** — both wall times stay within a tolerance of this machine's
//!    recorded baseline (skipped with a warning when the machine is busy or
//!    has no baseline yet).
//!
//! `accept` re-aligns, merges the new geometry into the case project (keeping
//! its photometric/output settings), renders the new golden and records this
//! machine's timings. `import` turns a folder of frames into a candidate case.
//!
//! ```text
//! cargo build -p aurastitch-cli --release
//! cargo run -p aurastitch-tests --release --bin corpus -- verify
//! cargo run -p aurastitch-tests --release --bin corpus -- run [--case VV-004] [--tag dng]
//! cargo run -p aurastitch-tests --release --bin corpus -- accept --case VV-004
//! cargo run -p aurastitch-tests --release --bin corpus -- import --from <dir> --id Waves-01 --tags waves,buildings
//! ```

#[path = "../ssim.rs"]
#[allow(dead_code)]
mod ssim;

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context as _, Result};
use clap::{Parser, Subcommand};
use image::{DynamicImage, GenericImageView as _};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

/// Side of the blocks `compare_render` checks for local damage.
const BLOCK: u32 = 64;
/// Share of the CPU other programs may use before timings are not trusted.
const MAX_BACKGROUND_CPU: f64 = 0.3;
const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "tif", "tiff", "dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2",
    "heic", "heif",
];
/// Editor framing keys `accept` copies from a fresh `align` into the case project.
const FRAMING_KEYS: &[&str] = &[
    "projection",
    "output_width",
    "output_height",
    "crop_rect",
    "global_yaw_deg",
    "global_pitch_deg",
    "global_roll_deg",
    "rectilinear_hfov_deg",
    "view_offset_u",
    "view_offset_v",
    "projection_settings",
];

#[derive(Parser)]
#[command(about = "Real-photo corpus gate (correctness + speed of accepted stitches)")]
struct Cli {
    /// Corpus root (default: $AURASTITCH_CORPUS or <repo>/corpus).
    #[arg(long, global = true)]
    corpus: Option<PathBuf>,
    /// AuraStitch CLI binary (default: <repo>/target/release/aurastitch-cli).
    #[arg(long, global = true)]
    cli: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check that every manifest file is present with the recorded size and SHA-256.
    Verify {
        #[arg(long = "case")]
        cases: Vec<String>,
    },
    /// Run the gates on active cases.
    Run {
        #[arg(long = "case")]
        cases: Vec<String>,
        /// Only cases carrying this tag (repeatable; any match).
        #[arg(long = "tag")]
        tags: Vec<String>,
        #[arg(long)]
        skip_align: bool,
        #[arg(long)]
        skip_render: bool,
        /// Do not evaluate the speed gate.
        #[arg(long)]
        no_speed: bool,
        /// Fail the speed gate even when the machine looked busy.
        #[arg(long)]
        strict_speed: bool,
        /// Allowed slowdown over this machine's baseline (fraction).
        #[arg(long, default_value_t = 0.15)]
        speed_tolerance: f64,
        /// Keep run outputs (renders, logs) instead of deleting them on pass.
        #[arg(long)]
        keep: bool,
    },
    /// Re-align, merge geometry into the case project, render the new golden,
    /// record this machine's timings and mark the case active.
    Accept {
        #[arg(long = "case", required = true)]
        cases: Vec<String>,
        /// Keep the case project's camera solution (only re-render the golden).
        #[arg(long)]
        render_only: bool,
    },
    /// Add a candidate case from a folder of frames (APFS clone / copy).
    Import {
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        /// Free-text origin / licence note recorded in the manifest.
        #[arg(
            long,
            default_value = "owner capture (all rights reserved; not yet licensed for redistribution)"
        )]
        origin: String,
    },
    /// Re-record this machine's align/render wall times (median of --reps
    /// cold runs) without touching goldens. Refuses on a busy machine unless
    /// --force (the baseline is then flagged busy and not used as a gate).
    RecordTimings {
        #[arg(long = "case")]
        cases: Vec<String>,
        #[arg(long, default_value_t = 3)]
        reps: usize,
        #[arg(long)]
        force: bool,
    },
    /// List cases with status, tags and golden state.
    List,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let repo = repo_root();
    let corpus = cli
        .corpus
        .clone()
        .or_else(|| std::env::var_os("AURASTITCH_CORPUS").map(PathBuf::from))
        .unwrap_or_else(|| repo.join("corpus"));
    let exe = cli
        .cli
        .clone()
        .unwrap_or_else(|| repo.join("target/release/aurastitch-cli"));
    let mut manifest = Manifest::load(&corpus)?;
    match cli.cmd {
        Cmd::List => {
            for c in manifest.cases() {
                println!(
                    "{:16} {:9} imgs={:3} golden={:5} tags={}",
                    s(c, "id"),
                    s(c, "status"),
                    c["images"].as_u64().unwrap_or(0),
                    c.get("golden").is_some(),
                    c["tags"]
                        .as_array()
                        .map(|t| t
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(","))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        Cmd::Verify { cases } => verify(&corpus, &manifest, &cases),
        Cmd::Run {
            cases,
            tags,
            skip_align,
            skip_render,
            no_speed,
            strict_speed,
            speed_tolerance,
            keep,
        } => {
            require_cli(&exe)?;
            let opts = RunOpts {
                skip_align,
                skip_render,
                no_speed,
                strict_speed,
                speed_tolerance,
                keep,
            };
            run(&corpus, &exe, &manifest, &cases, &tags, &opts)
        }
        Cmd::Accept { cases, render_only } => {
            require_cli(&exe)?;
            for id in &cases {
                accept(&corpus, &exe, &mut manifest, id, render_only)?;
                manifest.save(&corpus)?;
            }
            Ok(())
        }
        Cmd::RecordTimings { cases, reps, force } => {
            require_cli(&exe)?;
            record_timings(&corpus, &exe, &manifest, &cases, reps.max(1), force)
        }
        Cmd::Import {
            from,
            id,
            tags,
            origin,
        } => {
            require_cli(&exe)?;
            import(&corpus, &exe, &mut manifest, &from, &id, &tags, &origin)?;
            manifest.save(&corpus)
        }
    }
}

// ---------------------------------------------------------------- manifest

struct Manifest(Value);

impl Manifest {
    fn load(corpus: &Path) -> Result<Self> {
        let p = corpus.join("manifest.json");
        let text = fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        Ok(Self(serde_json::from_str(&text)?))
    }
    fn save(&self, corpus: &Path) -> Result<()> {
        let mut text = serde_json::to_string_pretty(&self.0)?;
        text.push('\n');
        fs::write(corpus.join("manifest.json"), text)?;
        Ok(())
    }
    fn cases(&self) -> &[Value] {
        self.0["cases"].as_array().map(Vec::as_slice).unwrap_or(&[])
    }
    fn case_mut(&mut self, id: &str) -> Option<&mut Value> {
        self.0["cases"]
            .as_array_mut()?
            .iter_mut()
            .find(|c| c["id"] == id)
    }
    fn select(&self, ids: &[String], tags: &[String], active_only: bool) -> Result<Vec<&Value>> {
        for id in ids {
            if !self.cases().iter().any(|c| c["id"] == id.as_str()) {
                bail!("unknown case {id}");
            }
        }
        Ok(self
            .cases()
            .iter()
            .filter(|c| ids.is_empty() || ids.iter().any(|i| c["id"] == i.as_str()))
            .filter(|c| {
                tags.is_empty()
                    || c["tags"]
                        .as_array()
                        .is_some_and(|t| t.iter().any(|x| tags.iter().any(|w| x == w.as_str())))
            })
            .filter(|c| !active_only || !ids.is_empty() || c["status"] == "active")
            .collect())
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crate lives at <repo>/crates/<name>")
        .to_path_buf()
}

fn require_cli(exe: &Path) -> Result<()> {
    if !exe.is_file() {
        bail!(
            "AuraStitch CLI not found at {} — run `cargo build -p aurastitch-cli --release` or pass --cli",
            exe.display()
        );
    }
    Ok(())
}

fn sha256_file(p: &Path) -> Result<String> {
    let mut f = fs::File::open(p).with_context(|| format!("open {}", p.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

// ------------------------------------------------------------------ verify

fn verify(corpus: &Path, m: &Manifest, ids: &[String]) -> Result<()> {
    let mut bad = 0;
    for c in m.select(ids, &[], false)? {
        let dir = corpus.join("cases").join(s(c, "id"));
        let mut files: Vec<(String, &Value)> = c["source"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| (format!("source/{}", s(f, "name")), f))
            .collect();
        for r in c["references"].as_array().into_iter().flatten() {
            files.push((s(r, "file").to_string(), r));
        }
        if let Some(g) = c.get("golden") {
            files.push((s(g, "file").to_string(), g));
        }
        let mut case_bad = 0;
        for (rel, entry) in files {
            let p = dir.join(&rel);
            let want = s(entry, "sha256");
            match sha256_file(&p) {
                Ok(got) if got == want => {}
                Ok(got) => {
                    case_bad += 1;
                    println!("  {} {rel}: sha256 {got} != manifest {want}", s(c, "id"));
                }
                Err(e) => {
                    case_bad += 1;
                    println!("  {} {rel}: {e:#}", s(c, "id"));
                }
            }
        }
        println!(
            "{:16} {}",
            s(c, "id"),
            if case_bad == 0 { "ok" } else { "MISMATCH" }
        );
        bad += case_bad;
    }
    if bad > 0 {
        bail!("{bad} corpus file(s) missing or changed");
    }
    Ok(())
}

// --------------------------------------------------------------------- run

struct RunOpts {
    skip_align: bool,
    skip_render: bool,
    no_speed: bool,
    strict_speed: bool,
    speed_tolerance: f64,
    keep: bool,
}

#[derive(Default)]
struct CaseResult {
    failures: Vec<String>,
    notes: Vec<String>,
    align_s: Option<f64>,
    render_s: Option<f64>,
    metrics: serde_json::Map<String, Value>,
    /// Checks that missed their limit, known failures included.
    missed: Vec<&'static str>,
    speed_gated: usize,
}

impl CaseResult {
    /// Records a missed check. A `known_failures.<key> = { "max": x, "reason": .. }`
    /// entry downgrades exactly that check to an XFAIL note, and only while its
    /// value stays within `max`; everything else fails.
    fn miss(&mut self, c: &Value, key: &'static str, value: f64, msg: String) {
        self.missed.push(key);
        let known = &c["known_failures"][key];
        match known["max"].as_f64() {
            Some(max) if value <= max => {
                self.notes
                    .push(format!("XFAIL {key} ({}): {msg}", s(known, "reason")));
            }
            _ => self.failures.push(msg),
        }
    }

    /// `value` must be a number at or below `limit`.
    fn at_most(&mut self, c: &Value, key: &'static str, value: f64, limit: f64, what: &str) {
        self.metrics.insert(key.into(), json!(value));
        if !(value.is_finite() && limit.is_finite()) || value > limit {
            self.miss(
                c,
                key,
                value,
                format!("{what} {value:.4} (limit {limit:.4})"),
            );
        }
    }

    /// A render that solves the cameras again draws another geometry than the
    /// one `align` reported. That fails unless the golden was accepted so.
    fn check_solution_reuse(&mut self, golden: &Value, reused: bool) {
        let expected = golden["camera_solution_reused_at_render"] != false;
        if expected && !reused {
            self.failures.push(
                "render: solved the cameras again instead of using the stored solution".into(),
            );
        } else if !expected {
            self.notes.push(
                if reused {
                    "render uses the stored solution again: `accept` the case to require it"
                } else {
                    "render solves the cameras again, as accepted"
                }
                .into(),
            );
        }
    }

    /// Notes known failures of `stage` whose check passes again.
    fn note_xpass(&mut self, c: &Value, stage: &str) {
        for (k, v) in c["known_failures"].as_object().into_iter().flatten() {
            if k.starts_with(stage) && !self.missed.contains(&k.as_str()) {
                self.notes.push(format!(
                    "XPASS {k}: passes again — remove known_failures.{k} ({})",
                    s(v, "reason")
                ));
            }
        }
    }
}

fn run(
    corpus: &Path,
    exe: &Path,
    m: &Manifest,
    ids: &[String],
    tags: &[String],
    o: &RunOpts,
) -> Result<()> {
    let host = host_key();
    let timings = load_timings(corpus, &host);
    let stamp = chrono_stamp();
    let run_root = corpus.join("runs").join(&stamp);
    fs::create_dir_all(&run_root)?;
    let mut summary = Vec::new();
    let mut failed = 0;
    let (mut speed_gated, mut speed_stages) = (0, 0);
    let selected = m.select(ids, tags, true)?;
    if selected.is_empty() {
        bail!("no cases selected");
    }
    for c in selected {
        let id = s(c, "id");
        let out = run_root.join(id);
        fs::create_dir_all(&out)?;
        let r = run_case(corpus, exe, c, &out, o, timings.get(id));
        let r = match r {
            Ok(r) => r,
            Err(e) => CaseResult {
                failures: vec![format!("error: {e:#}")],
                ..Default::default()
            },
        };
        speed_gated += r.speed_gated;
        speed_stages += usize::from(r.align_s.is_some()) + usize::from(r.render_s.is_some());
        let ok = r.failures.is_empty();
        if !ok {
            failed += 1;
        }
        println!(
            "{:16} {}  align {:>7}  render {:>7}  {}",
            id,
            if ok { "PASS" } else { "FAIL" },
            r.align_s.map(|t| format!("{t:.2}s")).unwrap_or("-".into()),
            r.render_s.map(|t| format!("{t:.2}s")).unwrap_or("-".into()),
            r.failures
                .iter()
                .chain(&r.notes)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ")
        );
        summary.push(json!({
            "id": id, "pass": ok, "failures": r.failures, "notes": r.notes,
            "align_s": r.align_s, "render_s": r.render_s, "metrics": r.metrics,
        }));
        if ok && !o.keep {
            let _ = fs::remove_dir_all(&out);
        }
    }
    let report = json!({ "host": host, "stamp": stamp, "cli": exe, "cases": summary });
    fs::write(
        run_root.join("summary.json"),
        serde_json::to_string_pretty(&report)? + "\n",
    )?;
    println!("summary: {}", run_root.join("summary.json").display());
    if !o.no_speed {
        println!("speed: {speed_gated} of {speed_stages} timings were checked against a baseline");
        if speed_gated == 0 {
            if o.strict_speed {
                bail!("no timing was speed-gated (--strict-speed)");
            }
            println!("WARNING: speed was NOT checked in this run");
        }
    }
    if failed > 0 {
        bail!("{failed} case(s) failed the corpus gate");
    }
    Ok(())
}

fn run_case(
    corpus: &Path,
    exe: &Path,
    c: &Value,
    out: &Path,
    o: &RunOpts,
    baseline: Option<&Value>,
) -> Result<CaseResult> {
    let id = s(c, "id");
    let dir = corpus.join("cases").join(id);
    let mut r = CaseResult::default();
    let golden = c
        .get("golden")
        .ok_or_else(|| anyhow!("case has no golden — run `accept --case {id}`"))?;
    check_sources_present(&dir, c)?;
    let project: Value = serde_json::from_str(&fs::read_to_string(dir.join(s(c, "project")))?)?;

    if !o.skip_align {
        let busy = machine_busy();
        let (aligned, report, secs) = align(exe, &dir, c, &project, out)?;
        r.align_s = Some(secs);
        let summ = &report["summary"];
        let n = project["images"].as_array().map(Vec::len).unwrap_or(0);
        if summ["graph_connected"] != true {
            r.failures.push("align: graph not connected".into());
        }
        let solved = aligned["camera_solution"]["poses"]
            .as_object()
            .map(|p| p.len())
            .unwrap_or(0);
        if solved != n {
            r.failures
                .push(format!("align: {solved}/{n} images solved"));
        }
        let reproj = summ["mean_reprojection_error_px"]
            .as_f64()
            .unwrap_or(f64::NAN);
        let g_reproj = golden["align"]["mean_reprojection_px"]
            .as_f64()
            .unwrap_or(f64::NAN);
        let gates = &c["gates"];
        let reproj_limit = g_reproj * (1.0 + gate(gates, "align_reprojection_rel", 0.25))
            + gate(gates, "align_reprojection_abs_px", 0.5);
        r.at_most(
            c,
            "align_reprojection_px",
            reproj,
            reproj_limit,
            "align: mean reprojection px",
        );
        let d = solution_delta(&project["camera_solution"], &aligned["camera_solution"])?;
        r.at_most(
            c,
            "align_max_rel_rotation_deg",
            d.rel_rotation_deg,
            gate(gates, "align_max_rel_rotation_deg", 0.2),
            "align: camera rotations moved vs golden, deg",
        );
        r.at_most(
            c,
            "align_max_tilt_deg",
            d.tilt_deg,
            gate(gates, "align_max_tilt_deg", 0.2),
            "align: horizon tilted vs golden, deg",
        );
        r.at_most(
            c,
            "align_max_focal_rel",
            d.focal_rel,
            gate(gates, "align_max_focal_rel", 0.01),
            "align: relative focal change vs golden",
        );
        r.at_most(
            c,
            "align_framing_delta",
            framing_delta(&project["editor"], &aligned["editor"]),
            gate(gates, "align_max_framing_delta", 0.01),
            "align: framing (projection, canvas, crop, view) differs from golden, relative",
        );
        r.note_xpass(c, "align");
        let again = || Ok(align(exe, &dir, c, &project, out)?.2);
        r.align_s = Some(speed_gate(
            &mut r, o, baseline, "align_s", secs, busy, again,
        )?);
    }

    if !o.skip_render {
        let busy = machine_busy();
        let png = out.join("pano.png");
        let (secs, log) = export(exe, &dir.join(s(c, "project")), &png, &out.join("cache"))?;
        r.render_s = Some(secs);
        let _ = fs::remove_dir_all(out.join("cache"));
        r.check_solution_reuse(golden, solution_reused(&log));
        let got = image::open(&png).with_context(|| format!("decode {}", png.display()))?;
        let golden_png = dir.join(s(golden, "file"));
        if sha256_file(&golden_png)? != s(golden, "sha256") {
            bail!("golden render does not match its manifest hash (run `verify`)");
        }
        let want = image::open(&golden_png)?;
        compare_render(&mut r, c, &got, &want)?;
        r.note_xpass(c, "render");
        let again = || {
            let cache = out.join("cache");
            let t = export(exe, &dir.join(s(c, "project")), &png, &cache)?.0;
            let _ = fs::remove_dir_all(&cache);
            Ok(t)
        };
        r.render_s = Some(speed_gate(
            &mut r, o, baseline, "render_s", secs, busy, again,
        )?);
    }
    Ok(r)
}

/// Whether an export (its log) used the camera solution of the project.
fn solution_reused(log: &str) -> bool {
    log.contains("using persisted project camera solution")
}

fn gate(gates: &Value, k: &str, default: f64) -> f64 {
    gates[k].as_f64().unwrap_or(default)
}

fn check_sources_present(dir: &Path, c: &Value) -> Result<()> {
    for f in c["source"].as_array().into_iter().flatten() {
        let p = dir.join("source").join(s(f, "name"));
        let len = fs::metadata(&p)
            .with_context(|| format!("missing corpus source {}", p.display()))?
            .len();
        if Some(len) != f["bytes"].as_u64() {
            bail!("{} changed size (run `verify`)", p.display());
        }
    }
    Ok(())
}

fn source_paths(dir: &Path, project: &Value) -> Vec<PathBuf> {
    project["images"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["enabled"].as_bool().unwrap_or(true))
        .map(|i| dir.join(s(&i["image"], "path")))
        .collect()
}

fn align(
    exe: &Path,
    dir: &Path,
    c: &Value,
    project: &Value,
    out: &Path,
) -> Result<(Value, Value, f64)> {
    let aligned = out.join("aligned.json");
    let report = out.join("align-report.json");
    let mut cmd = Command::new(exe);
    cmd.arg("align");
    for a in c["align_args"].as_array().into_iter().flatten() {
        cmd.arg(a.as_str().unwrap_or_default());
    }
    cmd.arg("-i")
        .args(source_paths(dir, project))
        .arg("-o")
        .arg(&aligned)
        .arg("--report")
        .arg(&report);
    let t = Instant::now();
    let o = cmd.output().context("spawn aurastitch-cli align")?;
    let secs = t.elapsed().as_secs_f64();
    fs::write(
        out.join("align.log"),
        [o.stdout.as_slice(), o.stderr.as_slice()].concat(),
    )?;
    if !o.status.success() {
        bail!(
            "align exited with {} (see {}/align.log)",
            o.status,
            out.display()
        );
    }
    Ok((
        serde_json::from_str(&fs::read_to_string(&aligned)?)?,
        serde_json::from_str(&fs::read_to_string(&report)?)?,
        secs,
    ))
}

fn export(exe: &Path, project: &Path, png: &Path, cache: &Path) -> Result<(f64, String)> {
    let _ = fs::remove_dir_all(cache);
    let t = Instant::now();
    let o = Command::new(exe)
        .args(["export", "--format", "png", "--project"])
        .arg(project)
        .arg("--out")
        .arg(png)
        .arg("--cache-dir")
        .arg(cache)
        .output()
        .context("spawn aurastitch-cli export")?;
    let secs = t.elapsed().as_secs_f64();
    let log =
        String::from_utf8_lossy(&[o.stdout.as_slice(), o.stderr.as_slice()].concat()).into_owned();
    if let Some(parent) = png.parent() {
        fs::write(parent.join("export.log"), &log)?;
    }
    if !o.status.success() {
        bail!(
            "export exited with {}: {}",
            o.status,
            log.lines().last().unwrap_or("")
        );
    }
    Ok((secs, log))
}

struct SolutionDelta {
    rel_rotation_deg: f64,
    tilt_deg: f64,
    focal_rel: f64,
}

/// How far a camera solution moved from the golden one, matched by image
/// order. Poses are world-from-camera, so `Ri^T Rj` is independent of the world
/// frame (levelling and global yaw do not count); `Ri Rj^T` is not and would
/// miss a turn every camera makes in its own frame. The tilt is how far the
/// golden world's vertical moved, i.e. a changed horizon.
fn solution_delta(golden: &Value, run: &Value) -> Result<SolutionDelta> {
    let poses = |v: &Value| -> Result<Vec<(nalgebra::Matrix3<f64>, f64)>> {
        let obj = v["poses"]
            .as_object()
            .ok_or_else(|| anyhow!("camera solution without poses"))?;
        let mut keyed: Vec<(i64, &Value)> = obj
            .iter()
            .map(|(k, p)| (k.parse::<i64>().unwrap_or(i64::MAX), p))
            .collect();
        keyed.sort_by_key(|(k, _)| *k);
        keyed
            .into_iter()
            .map(|(_, p)| {
                let r = &p["rotation"];
                let mut m = nalgebra::Matrix3::zeros();
                for i in 0..3 {
                    for j in 0..3 {
                        m[(i, j)] = r[i][j].as_f64().ok_or_else(|| anyhow!("bad rotation"))?;
                    }
                }
                Ok((m, p["focal_length_px"].as_f64().unwrap_or(f64::NAN)))
            })
            .collect()
    };
    let (g, r) = (poses(golden)?, poses(run)?);
    if g.len() != r.len() {
        bail!(
            "solution sizes differ: golden {} vs run {}",
            g.len(),
            r.len()
        );
    }
    let angle = |m: nalgebra::Matrix3<f64>| {
        ((m.trace() - 1.0) / 2.0)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees()
    };
    let mut d = SolutionDelta {
        rel_rotation_deg: 0.0,
        tilt_deg: 0.0,
        focal_rel: 0.0,
    };
    let up = nalgebra::Vector3::y();
    for i in 0..g.len() {
        // `f64::max` drops NaN; a missing focal must not read as "unchanged".
        let focal = ((r[i].1 - g[i].1) / g[i].1).abs();
        if !focal.is_finite() {
            bail!("camera {i} has no usable focal length");
        }
        d.focal_rel = d.focal_rel.max(focal);
        let moved_up = r[i].0 * g[i].0.transpose() * up;
        d.tilt_deg = d
            .tilt_deg
            .max(moved_up.dot(&up).clamp(-1.0, 1.0).acos().to_degrees());
        for j in i + 1..g.len() {
            let ga = g[i].0.transpose() * g[j].0;
            let ra = r[i].0.transpose() * r[j].0;
            d.rel_rotation_deg = d.rel_rotation_deg.max(angle(ga.transpose() * ra));
        }
    }
    Ok(d)
}

/// Largest framing difference between two editor states: canvas and crop
/// numbers relative to the golden canvas, view angles per 20 degrees (0.2
/// degrees = 0.01), infinite for another projection or a missing value.
fn framing_delta(golden: &Value, run: &Value) -> f64 {
    if golden["projection"] != run["projection"] {
        return f64::INFINITY;
    }
    let canvas = golden["output_width"]
        .as_f64()
        .unwrap_or(0.0)
        .max(golden["output_height"].as_f64().unwrap_or(0.0))
        .max(1.0);
    let diff = |a: &Value, b: &Value, scale: f64| match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => (a - b).abs() / scale,
        (None, None) => 0.0,
        _ => f64::INFINITY,
    };
    let mut worst = 0.0f64;
    for k in ["output_width", "output_height"] {
        worst = worst.max(diff(&golden[k], &run[k], canvas));
    }
    for k in ["x", "y", "width", "height"] {
        worst = worst.max(diff(&golden["crop_rect"][k], &run["crop_rect"][k], canvas));
    }
    for k in [
        "global_yaw_deg",
        "global_pitch_deg",
        "global_roll_deg",
        "rectilinear_hfov_deg",
    ] {
        worst = worst.max(diff(&golden[k], &run[k], 20.0));
    }
    worst
}

fn compare_render(
    r: &mut CaseResult,
    c: &Value,
    got: &DynamicImage,
    want: &DynamicImage,
) -> Result<()> {
    let gates = &c["gates"];
    if got.dimensions() != want.dimensions() {
        r.failures.push(format!(
            "render: size {:?} != golden {:?}",
            got.dimensions(),
            want.dimensions()
        ));
        return Ok(());
    }
    let (a, b) = (got.to_rgba8(), want.to_rgba8());
    let (mut sum, mut n, mut big, mut alpha_mismatch) = (0u64, 0u64, 0u64, 0u64);
    // A ruined patch is invisible in whole-canvas fractions of a 60 MP render,
    // so the worst block is gated too.
    let blocks_x = a.width().div_ceil(BLOCK) as usize;
    let mut block_bad = vec![0u32; blocks_x * a.height().div_ceil(BLOCK) as usize];
    for ((x, y, pa), pb) in a.enumerate_pixels().zip(b.pixels()) {
        let block = (y / BLOCK) as usize * blocks_x + (x / BLOCK) as usize;
        let (oa, ob) = (pa[3] > 0, pb[3] > 0);
        if oa != ob {
            alpha_mismatch += 1;
            block_bad[block] += 1;
            continue;
        }
        if !oa {
            continue;
        }
        let d = (0..3)
            .map(|k| pa[k].abs_diff(pb[k]) as u64)
            .collect::<Vec<_>>();
        sum += d.iter().sum::<u64>();
        n += 1;
        if d.iter().any(|&x| x > 16) {
            big += 1;
            block_bad[block] += 1;
        }
    }
    let total = (a.width() as u64 * a.height() as u64).max(1);
    let mad = if n > 0 {
        sum as f64 / (3 * n) as f64
    } else {
        0.0
    };
    let big_frac = big as f64 / total as f64;
    let worst_block =
        f64::from(block_bad.iter().copied().max().unwrap_or(0)) / f64::from(BLOCK * BLOCK);
    let alpha_frac = alpha_mismatch as f64 / total as f64;
    // SSIM on a <= 1600 px long-side downscale keeps the gate fast on 60 MP
    // outputs while still seeing seam-scale changes.
    let scale = |im: &DynamicImage| {
        let (w, h) = im.dimensions();
        let f = (1600.0 / w.max(h) as f64).min(1.0);
        if f < 1.0 {
            im.resize_exact(
                ((w as f64 * f).round() as u32).max(1),
                ((h as f64 * f).round() as u32).max(1),
                image::imageops::FilterType::Triangle,
            )
        } else {
            im.clone()
        }
    };
    let (mean, min) = ssim::ssim_tiled_stats(&scale(got), &scale(want))?;
    r.metrics.insert("render_ssim_mean".into(), json!(mean));
    r.metrics.insert("render_ssim_min_tile".into(), json!(min));
    r.at_most(
        c,
        "render_mean_abs_diff",
        mad,
        gate(gates, "render_max_mean_abs_diff", 0.5),
        "render: mean abs diff",
    );
    r.at_most(
        c,
        "render_large_diff_frac",
        big_frac,
        gate(gates, "render_max_large_diff_frac", 0.001),
        "render: large-diff pixel fraction",
    );
    r.at_most(
        c,
        "render_worst_block_frac",
        worst_block,
        gate(gates, "render_max_worst_block_frac", 0.25),
        "render: large-diff fraction of the worst 64 px block",
    );
    r.at_most(
        c,
        "render_alpha_mismatch_frac",
        alpha_frac,
        gate(gates, "render_max_alpha_mismatch_frac", 0.0005),
        "render: alpha mismatch fraction",
    );
    r.at_most(
        c,
        "render_dssim",
        1.0 - mean,
        1.0 - gate(gates, "render_min_ssim", 0.995),
        "render: 1 - SSIM",
    );
    Ok(())
}

// ------------------------------------------------------------------- speed

fn host_key() -> String {
    let cpu = Command::new("sysctl")
        .args(["-n", "machdep.cpu.brand_string"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            fs::read_to_string("/proc/cpuinfo").ok().and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(str::to_string)
            })
        })
        .unwrap_or_else(|| "unknown-cpu".into());
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let slug: String = cpu
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let slug = slug
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    format!("{slug}-{cores}c-{}", std::env::consts::OS)
}

fn load_timings(corpus: &Path, host: &str) -> BTreeMap<String, Value> {
    fs::read_to_string(corpus.join("timings").join(format!("{host}.json")))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["cases"].as_object().cloned())
        .map(|m| m.into_iter().collect())
        .unwrap_or_default()
}

fn save_timing(
    corpus: &Path,
    host: &str,
    id: &str,
    align_s: Option<f64>,
    render_s: f64,
    busy: bool,
) -> Result<()> {
    let dir = corpus.join("timings");
    fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{host}.json"));
    let mut v: Value = fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({ "host": host, "cases": {} }));
    let mut entry = json!({ "render_s": round3(render_s), "recorded_at": chrono_stamp(), "machine_busy": busy });
    if let Some(a) = align_s {
        entry["align_s"] = json!(round3(a));
    } else if let Some(old) = v["cases"][id]["align_s"].as_f64() {
        entry["align_s"] = json!(old);
    }
    v["cases"][id] = entry;
    fs::write(&p, serde_json::to_string_pretty(&v)? + "\n")?;
    Ok(())
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Fraction of the whole CPU in use, sampled over about a second. Called only
/// while none of our own children run, so it is other programs' work; the load
/// average would count the gate's own previous case. `None` if unavailable.
fn background_cpu() -> Option<f64> {
    if cfg!(target_os = "macos") {
        // The first sample is the average since boot; the second is live.
        let o = Command::new("top")
            .args(["-l", "2", "-s", "1", "-n", "0"])
            .output()
            .ok()?;
        return parse_top_busy(&String::from_utf8_lossy(&o.stdout));
    }
    let read = || {
        let t = fs::read_to_string("/proc/stat").ok()?;
        let v: Vec<u64> = t
            .lines()
            .next()?
            .split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|x| x.parse().ok())
            .collect();
        Some((v.get(3)? + v.get(4)?, v.iter().sum::<u64>()))
    };
    let (idle0, all0) = read()?;
    std::thread::sleep(Duration::from_secs(1));
    let (idle1, all1) = read()?;
    let all = all1.checked_sub(all0).filter(|&d| d > 0)?;
    Some(1.0 - idle1.saturating_sub(idle0) as f64 / all as f64)
}

fn parse_top_busy(text: &str) -> Option<f64> {
    let line = text.lines().rfind(|l| l.starts_with("CPU usage"))?;
    let idle = line.split(',').find(|p| p.contains("idle"))?;
    let pct: f64 = idle.trim().split('%').next()?.trim().parse().ok()?;
    Some(1.0 - pct / 100.0)
}

/// Other programs use so much CPU that wall times are noise.
fn machine_busy() -> bool {
    background_cpu().is_some_and(|b| b > MAX_BACKGROUND_CPU)
}

/// Waits up to two minutes for other programs to go quiet; false if they do not.
fn wait_until_quiet() -> bool {
    (0..12).any(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_secs(9));
        }
        !machine_busy()
    })
}

/// Extra runs a slow stage gets before it counts as slow.
const SPEED_RETRIES: usize = 2;

/// Checks a wall time against this machine's baseline and returns the time
/// that counts. Noise only ever adds time, so a slow result is timed again and
/// the fastest run decides; a real slowdown stays slow in every run.
fn speed_gate(
    r: &mut CaseResult,
    o: &RunOpts,
    base: Option<&Value>,
    key: &str,
    secs: f64,
    busy: bool,
    mut again: impl FnMut() -> Result<f64>,
) -> Result<f64> {
    if o.no_speed {
        return Ok(secs);
    }
    let Some(b) = base.and_then(|b| b[key].as_f64()) else {
        r.notes.push(format!(
            "{key}: no baseline for this machine (`record-timings` records one)"
        ));
        return Ok(secs);
    };
    if base.is_some_and(|b| b["machine_busy"] == true) {
        r.notes.push(format!(
            "{key}: baseline was recorded on a busy machine — not gated; re-run `record-timings` on a quiet machine"
        ));
        return Ok(secs);
    }
    let limit = b * (1.0 + o.speed_tolerance) + 0.3;
    r.metrics.insert(format!("{key}_baseline"), json!(b));
    let mut best = secs;
    for _ in 0..SPEED_RETRIES {
        if best <= limit {
            break;
        }
        best = best.min(again()?);
    }
    r.speed_gated += 1;
    if best > limit {
        let msg = format!(
            "speed: {key} {best:.2}s > {limit:.2}s (baseline {b:.2}s, best of {})",
            SPEED_RETRIES + 1
        );
        // Sample again: something may have started during the run.
        if !o.strict_speed && (busy || machine_busy()) {
            r.speed_gated -= 1;
            r.notes.push(format!("{msg} — machine busy, not gated"));
        } else {
            r.failures.push(msg);
        }
    }
    Ok(best)
}

fn chrono_stamp() -> String {
    // UTC yyyymmddThhmmssZ without a date crate.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (h, mi, se) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // Civil-from-days (H. Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}T{h:02}{mi:02}{se:02}Z")
}

// ------------------------------------------------------------------ accept

fn record_timings(
    corpus: &Path,
    exe: &Path,
    m: &Manifest,
    ids: &[String],
    reps: usize,
    force: bool,
) -> Result<()> {
    let host = host_key();
    for c in m.select(ids, &[], true)? {
        let id = s(c, "id");
        let dir = corpus.join("cases").join(id);
        check_sources_present(&dir, c)?;
        let project: Value = serde_json::from_str(&fs::read_to_string(dir.join(s(c, "project")))?)?;
        let work = corpus
            .join("runs")
            .join(format!("timings-{}", chrono_stamp()))
            .join(id);
        fs::create_dir_all(&work)?;
        let (mut aligns, mut renders, mut busy) = (Vec::new(), Vec::new(), false);
        for _ in 0..reps {
            if !wait_until_quiet() {
                if !force {
                    let _ = fs::remove_dir_all(&work);
                    bail!("other programs keep the CPU busy: not recording timings; retry when quiet or pass --force");
                }
                busy = true;
            }
            aligns.push(align(exe, &dir, c, &project, &work)?.2);
            let png = work.join("pano.png");
            renders.push(export(exe, &dir.join(s(c, "project")), &png, &work.join("cache"))?.0);
            let _ = fs::remove_file(&png);
        }
        let _ = fs::remove_dir_all(&work);
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let (a, r) = (median(&mut aligns), median(&mut renders));
        save_timing(corpus, &host, id, Some(a), r, busy)?;
        let ptgui = c["ptgui_12_27_stitch_s"].as_f64();
        println!(
            "{id:16} align {a:.2}s  render {r:.2}s{}",
            ptgui
                .map(|p| format!("  (PTGui 12.27 stitch {p:.2}s on the reference machine)"))
                .unwrap_or_default()
        );
    }
    Ok(())
}

fn accept(corpus: &Path, exe: &Path, m: &mut Manifest, id: &str, render_only: bool) -> Result<()> {
    let c = m
        .case_mut(id)
        .ok_or_else(|| anyhow!("unknown case {id}"))?
        .clone();
    let dir = corpus.join("cases").join(id);
    check_sources_present(&dir, &c)?;
    let project_path = dir.join(s(&c, "project"));
    let mut project: Value = serde_json::from_str(&fs::read_to_string(&project_path)?)?;
    let work = corpus
        .join("runs")
        .join(format!("accept-{}", chrono_stamp()))
        .join(id);
    fs::create_dir_all(&work)?;
    let host = host_key();
    let mut align_s = None;
    let busy = machine_busy();

    if !render_only {
        if project["images"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|i| i["enabled"] == false)
        {
            bail!("{id}: projects with disabled images are not supported by accept (ids would renumber)");
        }
        let (aligned, report, secs) = align(exe, &dir, &c, &project, &work)?;
        align_s = Some(secs);
        if report["summary"]["graph_connected"] != true {
            bail!("{id}: fresh align does not connect all images — not accepting");
        }
        let imgs = project["images"].as_array_mut().unwrap();
        let al = aligned["images"].as_array().cloned().unwrap_or_default();
        if al.len() != imgs.len() {
            bail!(
                "{id}: align returned {} images, project has {}",
                al.len(),
                imgs.len()
            );
        }
        for (i, a) in imgs.iter_mut().zip(&al) {
            i["id"] = a["id"].clone();
            i["lens_group_id"] = a["lens_group_id"].clone();
        }
        for k in [
            "control_points",
            "camera_solution",
            "lens_groups",
            "metadata_placement",
        ] {
            project[k] = aligned[k].clone();
        }
        for k in FRAMING_KEYS {
            if let Some(v) = aligned["editor"].get(*k) {
                project["editor"][*k] = v.clone();
            }
        }
    }

    let golden_rel = "golden/aurastitch.png";
    let golden = dir.join(golden_rel);
    fs::create_dir_all(golden.parent().unwrap())?;
    // Render from a sibling copy and move both files into place only once the
    // export succeeded, so a failure leaves the accepted state untouched.
    let new_project = dir.join("project.accept-tmp.json");
    let new_golden = golden.with_file_name("accept-tmp.png");
    if render_only {
        fs::copy(&project_path, &new_project)?;
    } else {
        fs::write(&new_project, serde_json::to_string_pretty(&project)? + "\n")?;
    }
    let rendered = export(exe, &new_project, &new_golden, &work.join("cache")).and_then(|r| {
        image::image_dimensions(&new_golden)?;
        Ok(r)
    });
    let _ = fs::remove_dir_all(&work);
    let (render_s, log) = match rendered {
        Ok(r) => r,
        Err(e) => {
            let _ = fs::remove_file(&new_project);
            let _ = fs::remove_file(&new_golden);
            return Err(e);
        }
    };
    fs::rename(&new_golden, &golden)?;
    fs::rename(&new_project, &project_path)?;
    let reused = solution_reused(&log);
    let (w, h) = image::image_dimensions(&golden)?;
    let reproj = project["camera_solution"]["mean_reprojection_error_px"].as_f64();
    let commit = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(repo_root())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .current_dir(repo_root())
        .output()
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(true);
    let entry = m.case_mut(id).unwrap();
    entry["golden"] = json!({
        "file": golden_rel,
        "sha256": sha256_file(&golden)?,
        "width": w, "height": h,
        "accepted_at": chrono_stamp(),
        "accepted_commit": commit,
        "accepted_tree_dirty": dirty,
        "camera_solution_reused_at_render": reused,
        "align": { "mean_reprojection_px": reproj },
    });
    if entry["status"] == "candidate" {
        entry["status"] = json!("active");
    }
    save_timing(corpus, &host, id, align_s, render_s, busy)?;
    println!(
        "{id:16} accepted  {w}x{h}  align {}  render {render_s:.2}s{}{}",
        align_s.map(|t| format!("{t:.2}s")).unwrap_or("-".into()),
        if busy {
            "  (machine busy: timings provisional)"
        } else {
            ""
        },
        if reused {
            ""
        } else {
            "  (render re-solved the solution!)"
        },
    );
    Ok(())
}

// ------------------------------------------------------------------ import

fn import(
    corpus: &Path,
    exe: &Path,
    m: &mut Manifest,
    from: &Path,
    id: &str,
    tags: &[String],
    origin: &str,
) -> Result<()> {
    if m.cases().iter().any(|c| c["id"] == id) {
        bail!("case {id} already exists");
    }
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    {
        bail!("case id must be [A-Za-z0-9_-]+");
    }
    let mut frames: Vec<PathBuf> = fs::read_dir(from)
        .with_context(|| format!("read {}", from.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| IMAGE_EXTS.contains(&e.to_lowercase().as_str()))
        })
        .collect();
    frames.sort();
    if frames.len() < 2 {
        bail!("need at least two frames in {}", from.display());
    }
    let dir = corpus.join("cases").join(id);
    let src_dir = dir.join("source");
    fs::create_dir_all(&src_dir)?;
    let mut files = Vec::new();
    for f in &frames {
        let name = f.file_name().unwrap();
        let dst = src_dir.join(name);
        // APFS clone where possible (no extra disk), plain copy otherwise.
        let cloned = cfg!(target_os = "macos")
            && Command::new("cp")
                .args(["-c", "-p"])
                .arg(f)
                .arg(&dst)
                .status()
                .is_ok_and(|s| s.success());
        if !cloned {
            fs::copy(f, &dst)?;
        }
        files.push(json!({
            "name": name.to_string_lossy(),
            "bytes": fs::metadata(&dst)?.len(),
            "sha256": sha256_file(&dst)?,
        }));
    }
    // A default-settings project from a fresh align; `accept` renders the golden.
    let project = dir.join("project.aurastitch.json");
    let o = Command::new(exe)
        .arg("align")
        .arg("--level-from-lines")
        .arg("-i")
        .args(frames.iter().map(|f| src_dir.join(f.file_name().unwrap())))
        .arg("-o")
        .arg(&project)
        .output()?;
    if !o.status.success() {
        bail!(
            "align failed for the new case: {}",
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .last()
                .unwrap_or("")
        );
    }
    let cases = m.0["cases"].as_array_mut().unwrap();
    cases.push(json!({
        "id": id,
        "status": "candidate",
        "tags": tags,
        "images": files.len(),
        "origin": origin,
        "source": files,
        "project": "project.aurastitch.json",
        "align_args": ["--level-from-lines"],
        "references": [],
    }));
    println!(
        "{id}: imported {} frames as a candidate. Review {} (settings), then `accept --case {id}`.",
        frames.len(),
        project.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use nalgebra::{Matrix3, Rotation3, Vector3};

    fn solution(rots: &[Matrix3<f64>], focal: f64) -> Value {
        let poses: serde_json::Map<String, Value> = rots
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let rows: Vec<Vec<f64>> = (0..3)
                    .map(|a| (0..3).map(|b| r[(a, b)]).collect())
                    .collect();
                (
                    i.to_string(),
                    json!({ "rotation": rows, "focal_length_px": focal }),
                )
            })
            .collect();
        json!({ "poses": poses })
    }

    fn yaw(deg: f64) -> Matrix3<f64> {
        *Rotation3::from_axis_angle(&Vector3::y_axis(), deg.to_radians()).matrix()
    }

    #[test]
    fn solution_delta_ignores_a_new_world_heading_only() {
        let rots = [yaw(0.0), yaw(30.0), yaw(61.0)];
        let golden = solution(&rots, 1000.0);
        let d = solution_delta(&golden, &solution(&rots.map(|r| yaw(17.0) * r), 1000.0)).unwrap();
        assert!(d.rel_rotation_deg < 1e-5 && d.tilt_deg < 1e-5);
        assert_eq!(d.focal_rel, 0.0);
    }

    #[test]
    fn solution_delta_reports_a_common_pitch_and_a_tilted_horizon() {
        let rots: Vec<_> = (0..8).map(|i| yaw(45.0 * f64::from(i))).collect();
        let golden = solution(&rots, 1000.0);
        let g = *Rotation3::from_axis_angle(&Vector3::x_axis(), 5f64.to_radians()).matrix();
        // Every camera pitched in its own frame: a different panorama.
        let own: Vec<_> = rots.iter().map(|r| r * g).collect();
        let d = solution_delta(&golden, &solution(&own, 1000.0)).unwrap();
        assert!(
            (d.rel_rotation_deg - 10.0).abs() < 1e-6,
            "{}",
            d.rel_rotation_deg
        );
        // The world tilted as a whole: same panorama, crooked horizon.
        let world: Vec<_> = rots.iter().map(|r| g * r).collect();
        let d = solution_delta(&golden, &solution(&world, 1000.0)).unwrap();
        assert!(d.rel_rotation_deg < 1e-5);
        assert!((d.tilt_deg - 5.0).abs() < 1e-6, "{}", d.tilt_deg);
    }

    #[test]
    fn solution_delta_reports_a_moved_camera_and_focal() {
        let golden = solution(&[yaw(0.0), yaw(30.0), yaw(60.0)], 1000.0);
        let run = solution(&[yaw(0.0), yaw(30.5), yaw(60.0)], 1012.0);
        let d = solution_delta(&golden, &run).unwrap();
        assert!((d.rel_rotation_deg - 0.5).abs() < 1e-6);
        assert!((d.focal_rel - 0.012).abs() < 1e-9);
        let mut broken = golden.clone();
        broken["poses"]["1"]["focal_length_px"] = Value::Null;
        assert!(solution_delta(&golden, &broken).is_err());
    }

    #[test]
    fn framing_delta_sees_projection_crop_and_view_changes() {
        let e = json!({ "projection": "Cylindrical", "output_width": 1000, "output_height": 500,
            "crop_rect": { "x": 10, "y": 10, "width": 900, "height": 400 }, "global_roll_deg": 0.0 });
        assert_eq!(framing_delta(&e, &e), 0.0);
        let with = |f: &dyn Fn(&mut Value)| {
            let mut v = e.clone();
            f(&mut v);
            framing_delta(&e, &v)
        };
        assert!(with(&|v| v["projection"] = json!("Rectilinear")).is_infinite());
        assert!(with(&|v| v["crop_rect"] = Value::Null).is_infinite());
        assert!((with(&|v| v["crop_rect"]["y"] = json!(60)) - 0.05).abs() < 1e-12);
        assert!((with(&|v| v["global_roll_deg"] = json!(1.0)) - 0.05).abs() < 1e-12);
    }

    #[test]
    fn compare_render_fails_a_small_ruined_patch_of_a_large_render() {
        let img = image::RgbaImage::from_fn(2048, 2048, |x, y| {
            image::Rgba([(x / 8) as u8, (y / 8) as u8, 90, 255])
        });
        let a = DynamicImage::ImageRgba8(img.clone());
        let mut bad = img;
        for y in 500..560 {
            for x in 500..560 {
                bad.put_pixel(x, y, image::Rgba([255, 0, 255, 255]));
            }
        }
        let mut r = CaseResult::default();
        compare_render(&mut r, &json!({}), &DynamicImage::ImageRgba8(bad), &a).unwrap();
        assert!(
            r.missed.contains(&"render_worst_block_frac"),
            "{:?}",
            r.missed
        );
        assert!(!r.missed.contains(&"render_large_diff_frac"));
    }

    #[test]
    fn top_output_gives_the_live_busy_fraction() {
        let t = "CPU usage: 50.0% user, 40.0% sys, 10.0% idle \nx\nCPU usage: 5.12% user, 7.38% sys, 87.50% idle \n";
        assert!((parse_top_busy(t).unwrap() - 0.125).abs() < 1e-9);
        assert!(parse_top_busy("nothing").is_none());
    }

    #[test]
    fn compare_render_passes_identical_and_fails_shifted_pixels() {
        let mut img = image::RgbaImage::new(64, 48);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 4) as u8, (y * 5) as u8, ((x + y) * 2) as u8, 255]);
        }
        let a = DynamicImage::ImageRgba8(img.clone());
        let mut r = CaseResult::default();
        compare_render(&mut r, &json!({}), &a, &a).unwrap();
        assert!(r.failures.is_empty(), "{:?}", r.failures);

        for p in img.pixels_mut().take(64 * 10) {
            p[0] = p[0].wrapping_add(80);
        }
        let mut r = CaseResult::default();
        compare_render(&mut r, &json!({}), &DynamicImage::ImageRgba8(img), &a).unwrap();
        assert!(!r.failures.is_empty());

        let small = DynamicImage::ImageRgba8(image::RgbaImage::new(32, 48));
        let mut r = CaseResult::default();
        compare_render(&mut r, &json!({}), &small, &a).unwrap();
        assert!(r.failures[0].contains("size"));
    }

    #[test]
    fn stamp_is_compact_utc() {
        let s = chrono_stamp();
        assert_eq!(s.len(), 16);
        assert!(s.starts_with("20") && s.ends_with('Z') && s.as_bytes()[8] == b'T');
    }
}

#[cfg(test)]
mod known_failure_tests {
    use super::*;

    #[test]
    fn a_known_failure_covers_only_its_own_check_up_to_its_bound() {
        let case = json!({ "known_failures": {
            "align_max_tilt_deg": { "max": 3.0, "reason": "tracked" } } });
        let mut r = CaseResult::default();
        r.at_most(&case, "align_max_tilt_deg", 2.7, 0.2, "tilt");
        assert!(r.failures.is_empty() && r.notes[0].starts_with("XFAIL align_max_tilt_deg"));
        r.note_xpass(&case, "align");
        assert_eq!(r.notes.len(), 1);
        r.at_most(&case, "align_max_tilt_deg", 3.4, 0.2, "tilt");
        r.at_most(&case, "align_max_focal_rel", 0.5, 0.01, "focal");
        r.at_most(
            &case,
            "align_reprojection_px",
            f64::NAN,
            1.0,
            "reprojection",
        );
        assert_eq!(r.failures.len(), 3);

        let mut r = CaseResult::default();
        r.at_most(&case, "align_max_tilt_deg", 0.1, 0.2, "tilt");
        r.note_xpass(&case, "align");
        assert!(r.failures.is_empty() && r.notes[0].starts_with("XPASS align_max_tilt_deg"));
    }

    #[test]
    fn a_new_solve_at_render_fails_unless_accepted() {
        let check = |golden: Value, reused| {
            let mut r = CaseResult::default();
            r.check_solution_reuse(&golden, reused);
            (r.failures.len(), r.notes.len())
        };
        let reuses = json!({ "camera_solution_reused_at_render": true });
        let solves = json!({ "camera_solution_reused_at_render": false });
        assert_eq!(check(reuses.clone(), true), (0, 0));
        assert_eq!(check(reuses, false), (1, 0));
        assert_eq!(check(json!({}), false), (1, 0));
        assert_eq!(check(solves.clone(), false), (0, 1));
        assert_eq!(check(solves, true), (0, 1));
    }

    #[test]
    fn a_slow_stage_fails_only_when_every_run_is_slow() {
        let o = RunOpts {
            skip_align: false,
            skip_render: false,
            no_speed: false,
            strict_speed: true,
            speed_tolerance: 0.15,
            keep: false,
        };
        let base = json!({ "render_s": 10.0, "machine_busy": false });
        let gate = |times: [f64; 2]| {
            let mut r = CaseResult::default();
            let mut later = times.into_iter();
            let best = speed_gate(&mut r, &o, Some(&base), "render_s", 15.0, false, || {
                Ok(later.next().unwrap())
            })
            .unwrap();
            (best, r.failures.len(), r.speed_gated)
        };
        assert_eq!(gate([14.0, 10.5]), (10.5, 0, 1));
        assert_eq!(gate([14.0, 13.0]), (13.0, 1, 1));
    }

    #[test]
    fn a_missing_golden_value_fails_instead_of_disabling_the_check() {
        let mut r = CaseResult::default();
        r.at_most(
            &json!({}),
            "align_reprojection_px",
            1.0,
            f64::NAN,
            "reprojection",
        );
        assert_eq!(r.failures.len(), 1);
    }
}
