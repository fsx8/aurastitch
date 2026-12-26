use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::Context as _;
use aurastitch_metrics::now_rfc3339_utc_or_epoch as now_rfc3339_utc;
use serde::{Deserialize, Serialize};

fn relativize_for_base(base_dir: &Path, p: &Path) -> anyhow::Result<PathBuf> {
    // Delegates to the shared helper (aurastitch_project::project_rel_path):
    // the local diff_paths used to skip `ParentDir` components of the BASE
    // when emitting `..`, so a `--out ../manifest.json` (cwd /w/sub, base
    // /w/sub/..) stored frame paths relative to /w instead of /w/sub, and
    // symlinked dirs diverged the same way. The shared implementation
    // canonicalizes both sides and counts every base component.
    Ok(aurastitch_project::project_rel_path(base_dir, p))
}

fn is_video_ext(p: &Path) -> bool {
    let Some(ext) = p.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VideoIngestCameraV1 {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_video: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoIngestFrameV1 {
    pub index: u32,
    pub name: String,
    /// One path per camera, aligned with `cameras` ordering.
    pub images: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pts_ms: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VideoDroppedFrameV1 {
    pub key: String,
    pub missing_camera_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VideoFramesManifestV1 {
    pub version: u32,
    pub created_at: String,
    pub cameras: Vec<VideoIngestCameraV1>,
    pub frames: Vec<VideoIngestFrameV1>,
    #[serde(default)]
    pub dropped: Vec<VideoDroppedFrameV1>,
}

pub fn strict_sequence_lock_policy() -> aurastitch_project::SequenceLockPolicyV1 {
    aurastitch_project::SequenceLockPolicyV1 {
        lock_poses: true,
        lock_lens: true,
        lock_distortion: true,
        lock_principal_point: true,
        lock_shift: true,
        lock_viewpoint: true,
        lock_rolling_shutter: true,
    }
}

pub fn compute_alignment_lock_from_reference_project(
    reference_project_path: &Path,
    cache_dir: &Path,
    ba_backend: aurastitch_core::ba_backend::BaBackend,
) -> anyhow::Result<aurastitch_project::SequenceAlignmentLockV1> {
    let project = aurastitch_project::AuraProjectV1::load_json(reference_project_path)
        .with_context(|| {
            format!(
                "load reference project {}",
                reference_project_path.display()
            )
        })?;
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir.to_path_buf());
    pipeline.set_gpu_enabled(false);
    let artifacts =
        pipeline.compute_alignment_artifacts(reference_project_path, &project, ba_backend)?;
    let pairs =
        aurastitch_pipeline::sequence::connected_pairs_from_observations(&artifacts.obs_schema);

    let cameras: Vec<aurastitch_project::SequenceCameraSeedV1> = artifacts
        .ba
        .cameras
        .iter()
        .map(|c| aurastitch_project::SequenceCameraSeedV1 {
            rotation: c.rotation,
            translation: c.translation,
            focal_length_px: Some(c.focal_length_px),
            lens: c.lens,
            ca: c.ca,
        })
        .collect();

    Ok(aurastitch_project::SequenceAlignmentLockV1 {
        version: 1,
        // Determinism: this lock is used as an input to per-frame projects and can influence
        // downstream cache keys / tie-breaking. Keep it stable across runs.
        created_at: None,
        cameras,
        connected_pairs: pairs.into_iter().collect(),
        reference_mean_reprojection_error_px: Some(artifacts.ba.mean_reprojection_error),
    })
}

pub fn build_reuse_project_for_frame(
    reference: &aurastitch_project::AuraProjectV1,
    reference_dir: &Path,
    project_out_dir: &Path,
    frame_images_abs: &[PathBuf],
    alignment_lock: aurastitch_project::SequenceAlignmentLockV1,
) -> anyhow::Result<aurastitch_project::AuraProjectV1> {
    anyhow::ensure!(
        frame_images_abs.len() == reference.images.len(),
        "frame camera count mismatch: frame={} reference={}",
        frame_images_abs.len(),
        reference.images.len()
    );

    let mut proj = reference.clone();
    // Sidecar assets (masks, seam constraints, patches, OCIO) live relative
    // to the REFERENCE project dir; the per-frame project resolves them
    // against the JOB dir, so re-base them or frames silently render without
    // the user's masks/pins/patches.
    aurastitch_project::rebase_project_asset_paths(&mut proj, reference_dir, project_out_dir);
    for (i, img) in proj.images.iter_mut().enumerate() {
        let abs = &frame_images_abs[i];
        img.image.path = relativize_for_base(project_out_dir, abs)?;
        // Populate stable content hash for cache keys.
        img.image.content_hash = aurastitch_project::compute_image_hash_first_1mb(abs).ok();
        img.image.hash_mtime = std::fs::metadata(abs)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        // Video frame images usually lack EXIF; ensure we do not carry a stale snapshot.
        img.exif = None;
    }
    // Parameter reuse mode: seed cameras from the lock and disable optimization.
    proj.sequence = Some(aurastitch_project::SequenceSettingsV1 {
        enabled: true,
        lock: strict_sequence_lock_policy(),
        alignment_lock: Some(alignment_lock),
    });

    // Do not reuse reference control points across frames.
    proj.control_points = None;

    Ok(proj)
}

impl VideoFramesManifestV1 {
    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let m: Self =
            serde_json::from_slice(&bytes).with_context(|| format!("parse {}", path.display()))?;
        anyhow::ensure!(m.version == 1, "unsupported manifest version {}", m.version);
        Ok(m)
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        std::fs::write(path, bytes).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }
}

fn collect_matching_files(
    dir: &Path,
    glob: &globset::GlobMatcher,
    recursive: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if recursive {
        for ent in walkdir::WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !ent.file_type().is_file() {
                continue;
            }
            let p = ent.path();
            if glob.is_match(p.file_name().unwrap_or_default()) {
                out.push(p.to_path_buf());
            }
        }
    } else {
        for ent in std::fs::read_dir(dir).with_context(|| format!("read_dir {}", dir.display()))? {
            let ent = ent?;
            let p = ent.path();
            if p.is_file() && glob.is_match(p.file_name().unwrap_or_default()) {
                out.push(p);
            }
        }
    }
    out.sort();
    Ok(out)
}

pub struct BuildManifestOptions {
    pub pattern: String,
    pub recursive: bool,
    pub drop_incomplete: bool,
    /// Optional ingest FPS used to synthesize per-frame timestamps.
    pub fps: Option<f32>,
}

pub fn build_manifest_from_camera_dirs(
    camera_dirs: &[PathBuf],
    out_manifest_path: &Path,
    opts: BuildManifestOptions,
) -> anyhow::Result<VideoFramesManifestV1> {
    anyhow::ensure!(!camera_dirs.is_empty(), "need at least one --camera-dir");
    let base_dir = out_manifest_path.parent().unwrap_or_else(|| Path::new("."));

    let glob = globset::Glob::new(&opts.pattern)
        .with_context(|| format!("invalid glob pattern '{}'", opts.pattern))?
        .compile_matcher();

    let mut cameras: Vec<VideoIngestCameraV1> = Vec::with_capacity(camera_dirs.len());
    let mut by_cam: Vec<BTreeMap<String, PathBuf>> = Vec::with_capacity(camera_dirs.len());
    for (i, dir) in camera_dirs.iter().enumerate() {
        anyhow::ensure!(
            dir.is_dir(),
            "camera dir is not a directory: {}",
            dir.display()
        );
        let id = format!("cam{}", i);
        cameras.push(VideoIngestCameraV1 {
            id,
            label: None,
            source_video: None,
            frames_dir: Some(relativize_for_base(base_dir, dir)?),
        });
        let files = collect_matching_files(dir, &glob, opts.recursive)?;
        let mut map: BTreeMap<String, PathBuf> = BTreeMap::new();
        for f in files {
            let key = f
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("frame")
                .to_string();
            // Deterministic: if collisions happen, keep the lexicographically first full path.
            map.entry(key)
                .and_modify(|old| {
                    if f < *old {
                        *old = f.clone();
                    }
                })
                .or_insert(f);
        }
        by_cam.push(map);
    }

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    for m in &by_cam {
        all_keys.extend(m.keys().cloned());
    }

    let fps = opts.fps.filter(|v| v.is_finite() && *v > 0.0);

    let mut frames = Vec::new();
    let mut dropped = Vec::new();
    let mut ordinal = 0u32;
    for key in all_keys {
        let mut missing = Vec::new();
        for (cidx, cam) in cameras.iter().enumerate() {
            if !by_cam[cidx].contains_key(&key) {
                missing.push(cam.id.clone());
            }
        }
        if !missing.is_empty() {
            dropped.push(VideoDroppedFrameV1 {
                key: key.clone(),
                missing_camera_ids: missing,
            });
            if opts.drop_incomplete {
                continue;
            }
        }

        let stem = Path::new(&key)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("frame")
            .to_string();
        // Best-effort index: parse trailing digits (e.g. frame_000123 -> 123).
        let parsed_index = {
            let bytes = stem.as_bytes();
            let mut end = bytes.len();
            while end > 0 && bytes[end - 1].is_ascii_digit() {
                end -= 1;
            }
            if end < bytes.len() {
                stem[end..].parse::<u32>().ok()
            } else {
                None
            }
        };
        ordinal = ordinal.saturating_add(1);
        let index = parsed_index.unwrap_or(ordinal);
        let pts_ms = fps.map(|fps| (index.saturating_sub(1) as f64) * (1000.0 / fps as f64));

        let mut images = Vec::with_capacity(cameras.len());
        for (cidx, _dir) in camera_dirs.iter().enumerate() {
            let Some(p) = by_cam[cidx].get(&key) else {
                images.push(PathBuf::new());
                continue;
            };
            // Store in a form that can be resolved relative to the manifest.
            images.push(relativize_for_base(base_dir, p)?);
        }

        frames.push(VideoIngestFrameV1 {
            index,
            name: stem,
            images,
            pts_ms,
        });
    }

    Ok(VideoFramesManifestV1 {
        version: 1,
        created_at: now_rfc3339_utc(),
        cameras,
        frames,
        dropped,
    })
}

#[derive(Debug, Clone)]
pub struct ExtractFramesOptions {
    pub fps: Option<f32>,
    pub image_format: String, // png|jpg
    pub ffmpeg_bin: String,
}

fn ensure_tool_available(bin: &str) -> anyhow::Result<()> {
    let out = Command::new(bin)
        .arg("-version")
        .output()
        .with_context(|| format!("failed to run '{bin} -version'"))?;
    anyhow::ensure!(
        out.status.success(),
        "'{bin}' is present but returned non-zero exit code"
    );
    Ok(())
}

pub fn extract_frames_from_videos(
    camera_videos: &[PathBuf],
    out_dir: &Path,
    opts: ExtractFramesOptions,
) -> anyhow::Result<Vec<PathBuf>> {
    anyhow::ensure!(
        !camera_videos.is_empty(),
        "need at least one --camera-video"
    );
    std::fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;

    ensure_tool_available(&opts.ffmpeg_bin).with_context(|| {
        "video ingest requires ffmpeg (set --ffmpeg-bin or install 'ffmpeg')".to_string()
    })?;

    let fmt = opts.image_format.trim().to_ascii_lowercase();
    anyhow::ensure!(
        matches!(fmt.as_str(), "png" | "jpg" | "jpeg"),
        "unsupported --image-format '{fmt}' (expected png|jpg)"
    );
    let ext = if fmt == "jpeg" { "jpg" } else { fmt.as_str() };

    let mut cam_dirs = Vec::with_capacity(camera_videos.len());
    for (i, vid) in camera_videos.iter().enumerate() {
        anyhow::ensure!(vid.is_file(), "missing video file: {}", vid.display());
        if !is_video_ext(vid) {
            tracing::warn!("unusual video extension for {}", vid.display());
        }

        let cam_dir = out_dir.join(format!("cam{}/", i));
        // Idempotent re-ingest: clear the per-camera frame dir first, so a
        // re-extraction at a different --fps (or of a shorter clip) cannot
        // leave stale higher-numbered frames behind for the manifest to pick
        // up.
        let _ = std::fs::remove_dir_all(&cam_dir);
        std::fs::create_dir_all(&cam_dir)
            .with_context(|| format!("create {}", cam_dir.display()))?;
        let out_pattern = cam_dir.join(format!("frame_%06d.{ext}"));

        let mut cmd = Command::new(&opts.ffmpeg_bin);
        cmd.arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            // Overwrite without prompting (a second run sees EOF on the
            // prompt's stdin and otherwise exits non-zero).
            .arg("-y")
            // Never read stdin (same prompt hazard from scripted runs).
            .arg("-nostdin")
            .arg("-i")
            .arg(vid);
        if let Some(fps) = opts.fps {
            // Sample to a fixed frame rate.
            cmd.arg("-vf").arg(format!("fps={}", fps));
        }
        cmd.arg("-vsync")
            .arg("0")
            .arg("-start_number")
            .arg("1")
            .arg(out_pattern);

        let out = cmd
            .output()
            .with_context(|| format!("run ffmpeg for {}", vid.display()))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            anyhow::bail!(
                "ffmpeg extract failed for {}: {}",
                vid.display(),
                stderr.trim()
            );
        }

        cam_dirs.push(cam_dir);
    }
    Ok(cam_dirs)
}

#[derive(Debug, Clone)]
pub struct FfmpegEncodeOptions {
    pub fps: f32,
    pub codec: String,
    pub crf: u8,
    pub pix_fmt: String,
    pub ffmpeg_bin: String,
    /// ffmpeg input pattern relative to frames_dir (e.g. "frame_%06d.png").
    pub input_pattern: String,
}

pub fn encode_frames_to_video(
    frames_dir: &Path,
    out_video: &Path,
    opts: FfmpegEncodeOptions,
) -> anyhow::Result<()> {
    ensure_tool_available(&opts.ffmpeg_bin)
        .with_context(|| "video encode requires ffmpeg (set --ffmpeg-bin or install 'ffmpeg')")?;
    anyhow::ensure!(
        frames_dir.is_dir(),
        "frames dir missing: {}",
        frames_dir.display()
    );
    if let Some(parent) = out_video.parent() {
        std::fs::create_dir_all(parent)?;
    }

    anyhow::ensure!(
        opts.input_pattern.contains("%06d") || opts.input_pattern.contains("%d"),
        "--input-pattern must contain a printf-style frame number (e.g. frame_%06d.png)"
    );
    let input_pattern = frames_dir.join(&opts.input_pattern);

    let mut cmd = Command::new(&opts.ffmpeg_bin);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .arg("-framerate")
        .arg(format!("{}", opts.fps))
        .arg("-i")
        .arg(input_pattern)
        .arg("-an")
        .arg("-c:v")
        .arg(&opts.codec)
        .arg("-crf")
        .arg(format!("{}", opts.crf))
        .arg("-pix_fmt")
        .arg(&opts.pix_fmt)
        // Best-effort to reduce metadata nondeterminism.
        .arg("-map_metadata")
        .arg("-1")
        .arg("-fflags")
        .arg("+bitexact")
        .arg("-flags:v")
        .arg("+bitexact")
        .arg(out_video);

    let out = cmd.output().context("run ffmpeg encode")?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("ffmpeg encode failed: {}", stderr.trim());
    }
    anyhow::ensure!(
        out_video.is_file(),
        "encode did not produce {}",
        out_video.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn manifest_build_is_deterministic_and_drops_incomplete() {
        let tmp = tempdir().unwrap();
        let c0 = tmp.path().join("c0");
        let c1 = tmp.path().join("c1");
        std::fs::create_dir_all(&c0).unwrap();
        std::fs::create_dir_all(&c1).unwrap();

        // Unordered creation.
        std::fs::write(c0.join("frame_000002.png"), b"a").unwrap();
        std::fs::write(c0.join("frame_000001.png"), b"a").unwrap();
        std::fs::write(c1.join("frame_000001.png"), b"b").unwrap();
        // frame_000002 missing on c1 => dropped

        let out_manifest = tmp.path().join("manifest.json");
        let m = build_manifest_from_camera_dirs(
            &[c0.clone(), c1.clone()],
            &out_manifest,
            BuildManifestOptions {
                pattern: "frame_*.png".to_string(),
                recursive: false,
                drop_incomplete: true,
                fps: None,
            },
        )
        .unwrap();

        assert_eq!(m.frames.len(), 1);
        assert_eq!(m.frames[0].index, 1);
        assert_eq!(m.frames[0].name, "frame_000001");
        assert_eq!(m.dropped.len(), 1);
        assert_eq!(m.dropped[0].key, "frame_000002.png");
        assert_eq!(m.dropped[0].missing_camera_ids, vec!["cam1".to_string()]);

        // Stable ordering by key.
        let img0 = &m.frames[0].images[0];
        let img1 = &m.frames[0].images[1];
        assert!(img0.to_string_lossy().contains("c0"));
        assert!(img1.to_string_lossy().contains("c1"));
    }

    #[test]
    fn strict_lock_policy_is_all_true() {
        let p = strict_sequence_lock_policy();
        assert!(p.lock_poses);
        assert!(p.lock_lens);
        assert!(p.lock_distortion);
        assert!(p.lock_principal_point);
        assert!(p.lock_shift);
        assert!(p.lock_viewpoint);
        assert!(p.lock_rolling_shutter);
    }

    #[test]
    fn manifest_synthesizes_pts_ms_when_fps_is_provided() {
        let tmp = tempdir().unwrap();
        let c0 = tmp.path().join("c0");
        let c1 = tmp.path().join("c1");
        std::fs::create_dir_all(&c0).unwrap();
        std::fs::create_dir_all(&c1).unwrap();
        std::fs::write(c0.join("frame_000001.png"), b"a").unwrap();
        std::fs::write(c1.join("frame_000001.png"), b"b").unwrap();
        std::fs::write(c0.join("frame_000002.png"), b"a").unwrap();
        std::fs::write(c1.join("frame_000002.png"), b"b").unwrap();

        let out_manifest = tmp.path().join("manifest.json");
        let m = build_manifest_from_camera_dirs(
            &[c0, c1],
            &out_manifest,
            BuildManifestOptions {
                pattern: "frame_*.png".to_string(),
                recursive: false,
                drop_incomplete: true,
                fps: Some(25.0),
            },
        )
        .unwrap();
        assert_eq!(m.frames.len(), 2);
        assert_eq!(m.frames[0].pts_ms, Some(0.0));
        assert!((m.frames[1].pts_ms.unwrap_or(0.0) - 40.0).abs() < 1e-6);
    }
}
