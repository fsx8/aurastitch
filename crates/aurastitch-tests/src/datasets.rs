use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatasetPipeline {
    MockPreview,
    FinalQualityRender,
    CalibrationFit,
    ProjectPreview,
    PlanarMosaic,
    AlignmentAssistantPack,
    SequencePack,
    /// Real-photograph end-to-end stitch: runs the real AlignmentPipeline
    /// (feature detection + matching + Kabsch BA + focal sweep) on actual
    /// JPEG photos and gates on reprojection error / SSIM vs a golden. This is
    /// the only pipeline that exercises the real alignment path on real photos
    /// -- it is what catches regressions that the synthetic/mock suites cannot
    /// (see DECISIONS.md ADR-0001).
    RealPhotoStitch,
    /// Fisheye/ultra-wide gate: real-detector alignment plus a
    /// sub-pixel solve THROUGH `LensModelKind::FisheyeEquidistant`
    /// (`fisheye.json` in the dataset dir).
    FisheyeSolve,
    /// Dual-fisheye / one-shot-360 split gate: byte-exact
    /// `DualFisheyeProcessor` + `Oneshot360Config` extraction
    /// (`dual_fisheye.json` in the dataset dir; single stacked source).
    DualFisheyeSplit,
    /// Huge/out-of-core render gate: byte-identical output across
    /// the in-memory vs disk-backed `MemmapTiledOutput` paths over a chunked
    /// schedule (`out_of_core.json` in the dataset dir).
    OutOfCoreRender,
    /// Seam-constraint render gate (SEAM_EDITING E3): a project with a
    /// committed constraint sidecar renders baseline-stable AND every pin is
    /// respected in the solved seam map through the render path
    /// (`seam_constraints.json` in the dataset dir).
    SeamConstraints,
}

#[derive(Debug, Clone)]
pub struct DatasetPaths {
    pub name: String,
    pub inputs: Vec<PathBuf>,
    pub baseline: PathBuf,
    pub pipeline: DatasetPipeline,
    pub final_quality_config: Option<PathBuf>,
    pub calibration_config: Option<PathBuf>,
    pub project_path: Option<PathBuf>,
    pub baseline_metrics: Option<PathBuf>,
    pub sequence_config: Option<PathBuf>,
}

pub fn datasets_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("datasets")
}

pub fn baseline_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("baseline")
}

/// Photos of `name` that `fetch-photos` has not downloaded yet. Sets that are
/// not ours to commit list their files in `photos.json`; every other set has
/// no such file and never misses any.
pub fn missing_photos(name: &str) -> anyhow::Result<usize> {
    let dir = datasets_dir().join(name);
    let Some(list) = crate::photos::PhotoList::load(&dir)? else {
        return Ok(0);
    };
    Ok(list
        .photos
        .iter()
        .filter(|photo| !dir.join(&photo.file).is_file())
        .count())
}

/// The datasets that can run here. Sets with photos still to be fetched are
/// left out, so nothing in the repository needs the network.
pub fn list_datasets() -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(datasets_dir())? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let name = entry.file_name().to_string_lossy().to_string();
            if missing_photos(&name)? == 0 {
                names.push(name);
            }
        }
    }
    names.sort();
    Ok(names)
}

pub fn load_dataset(name: &str) -> anyhow::Result<DatasetPaths> {
    let dataset_path = datasets_dir().join(name);
    let calibration_cfg = dataset_path.join("calibration.json");
    let project_json = dataset_path.join("project.json");
    let assistant_cfg = dataset_path.join("assistant.json");
    let sequence_cfg = dataset_path.join("sequence.json");
    let fisheye_cfg = dataset_path.join("fisheye.json");
    let dual_fisheye_cfg = dataset_path.join("dual_fisheye.json");
    let out_of_core_cfg = dataset_path.join("out_of_core.json");
    let seam_constraints_cfg = dataset_path.join("seam_constraints.json");
    let (pipeline, baseline_path, final_quality_config, calibration_config) =
        if seam_constraints_cfg.is_file() {
            (
                DatasetPipeline::SeamConstraints,
                baseline_dir()
                    .join("seam_constraints")
                    .join(name)
                    .join("panorama.png"),
                None,
                None,
            )
        } else if sequence_cfg.is_file() {
            (
                DatasetPipeline::SequencePack,
                baseline_dir().join("sequence").join(name),
                None,
                None,
            )
        } else if assistant_cfg.is_file() {
            (
                DatasetPipeline::AlignmentAssistantPack,
                baseline_dir()
                    .join("alignment_assistant")
                    .join(name)
                    .join("assistant_report.json"),
                None,
                None,
            )
        } else if dual_fisheye_cfg.is_file() {
            (
                DatasetPipeline::DualFisheyeSplit,
                baseline_dir()
                    .join("dual_fisheye")
                    .join(name)
                    .join("split.json"),
                None,
                None,
            )
        } else if fisheye_cfg.is_file() {
            (
                DatasetPipeline::FisheyeSolve,
                baseline_dir()
                    .join("fisheye_solve")
                    .join(name)
                    .join("solve.json"),
                None,
                None,
            )
        } else if out_of_core_cfg.is_file() {
            (
                DatasetPipeline::OutOfCoreRender,
                baseline_dir()
                    .join("out_of_core")
                    .join(name)
                    .join("panorama.ppm"),
                None,
                None,
            )
        } else if calibration_cfg.is_file() {
            (
                DatasetPipeline::CalibrationFit,
                baseline_dir()
                    .join("calibration")
                    .join(name)
                    .join("fit.json"),
                None,
                Some(calibration_cfg),
            )
        } else if name.starts_with("rig-preview-") {
            (
                DatasetPipeline::ProjectPreview,
                baseline_dir()
                    .join("project_preview")
                    .join(name)
                    .join("preview.png"),
                None,
                None,
            )
        } else if name.starts_with("planar-mosaic-") {
            (
                DatasetPipeline::PlanarMosaic,
                baseline_dir()
                    .join("planar_mosaic")
                    .join(name)
                    .join("composite.ppm"),
                None,
                None,
            )
        } else if name.starts_with("final-quality-") {
            (
                DatasetPipeline::FinalQualityRender,
                baseline_dir()
                    .join("final_quality")
                    .join(name)
                    .join("panorama.ppm"),
                Some(dataset_path.join("final_quality.json")),
                None,
            )
        } else if name.starts_with("synthetic-photo-") {
            // Synthetic real-detector gates: rendered scenes run
            // through the SAME pipeline as real photos, against the single
            // canonical baseline (pure-Rust ORB pixels).
            (
                DatasetPipeline::RealPhotoStitch,
                baseline_dir()
                    .join("real_photo")
                    .join(name)
                    .join("panorama.png"),
                None,
                None,
            )
        } else if name.starts_with("real-") {
            // The rendered panorama is detector-deterministic (the pure-Rust
            // ORB is the only real detector), so each dataset compares against
            // one canonical baseline.
            (
                DatasetPipeline::RealPhotoStitch,
                baseline_dir()
                    .join("real_photo")
                    .join(name)
                    .join("panorama.png"),
                None,
                None,
            )
        } else {
            (
                DatasetPipeline::MockPreview,
                baseline_dir().join(name).join("panorama.ppm"),
                None,
                None,
            )
        };

    if !dataset_path.exists() {
        anyhow::bail!("dataset not found: {}", dataset_path.display());
    }
    let missing = missing_photos(name)?;
    if missing > 0 {
        anyhow::bail!(
            "dataset {name} has {missing} photos to download first: \
             cargo run -p aurastitch-tests --release --bin fetch-photos"
        );
    }

    let is_image = |p: &PathBuf| {
        let Some(ext) = p.extension().and_then(|s| s.to_str()) else {
            return false;
        };
        let ext = ext.to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "ppm"
                | "pnm"
                | "png"
                | "jpg"
                | "jpeg"
                | "tif"
                | "tiff"
                | "jp2"
                | "j2k"
                | "j2c"
                | "jpc"
                | "jpx"
        ) || aurastitch_core::raw::RawProcessor::is_raw_extension(&ext)
    };

    let mut inputs: Vec<PathBuf> = std::fs::read_dir(&dataset_path)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| is_image(p))
        .filter(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| !n.starts_with("mask") && !n.starts_with("expected"))
        })
        // Project assets (mask/seam-constraint sidecars under assets/) are
        // project state, never stitching inputs.
        .filter(|p| {
            !p.components()
                .any(|c| c.as_os_str() == std::ffi::OsStr::new("assets"))
        })
        .collect();
    inputs.sort();

    if !matches!(
        pipeline,
        DatasetPipeline::CalibrationFit
            | DatasetPipeline::AlignmentAssistantPack
            | DatasetPipeline::DualFisheyeSplit
    ) && inputs.len() < 2
    {
        anyhow::bail!("dataset {} needs at least 2 images", name);
    }

    let (project_path, baseline_metrics, sequence_config) =
        if pipeline == DatasetPipeline::ProjectPreview {
            if !project_json.is_file() {
                anyhow::bail!("project preview dataset {} missing project.json", name);
            }
            (
                Some(project_json),
                Some(
                    baseline_dir()
                        .join("project_preview")
                        .join(name)
                        .join("alignment.json"),
                ),
                None,
            )
        } else if pipeline == DatasetPipeline::SeamConstraints {
            if !project_json.is_file() {
                anyhow::bail!("seam constraints dataset {} missing project.json", name);
            }
            (
                Some(project_json),
                Some(
                    baseline_dir()
                        .join("seam_constraints")
                        .join(name)
                        .join("metrics.json"),
                ),
                None,
            )
        } else if pipeline == DatasetPipeline::PlanarMosaic {
            if !project_json.is_file() {
                anyhow::bail!("planar mosaic dataset {} missing project.json", name);
            }
            (
                Some(project_json),
                Some(
                    baseline_dir()
                        .join("planar_mosaic")
                        .join(name)
                        .join("solution.json"),
                ),
                None,
            )
        } else if pipeline == DatasetPipeline::SequencePack {
            if !sequence_cfg.is_file() {
                anyhow::bail!("sequence dataset {} missing sequence.json", name);
            }
            (
                None,
                Some(
                    baseline_dir()
                        .join("sequence")
                        .join(name)
                        .join("drift.json"),
                ),
                Some(sequence_cfg),
            )
        } else {
            (None, None, None)
        };

    Ok(DatasetPaths {
        name: name.to_string(),
        inputs,
        baseline: baseline_path,
        pipeline,
        final_quality_config,
        calibration_config,
        project_path,
        baseline_metrics,
        sequence_config,
    })
}

pub fn ensure_parent(path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_datasets_includes_expected_fixtures() {
        let names = list_datasets().unwrap();
        assert!(names.contains(&"indoor-5".to_string()), "{names:?}");
        assert!(names.contains(&"outdoor-5".to_string()), "{names:?}");
        assert!(names.contains(&"low-texture".to_string()), "{names:?}");
        assert!(
            names.contains(&"final-quality-blend-feather-radius".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-blend-exposure-fusion".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-exposure-mismatch".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-ghosting-mask".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-parallax-edge".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-smartmask-moving".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-smartmask-foliage".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"final-quality-smartmask-thin-overlap".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"calibration-wide".to_string()), "{names:?}");
        assert!(
            names.contains(&"calibration-fisheye".to_string()),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n.starts_with("rig-preview-")),
            "expected at least one rig-preview dataset: {names:?}"
        );
    }

    #[test]
    fn load_dataset_has_inputs_and_baseline_path() {
        let ds = load_dataset("indoor-5").unwrap();
        assert!(ds.inputs.len() >= 2);
        assert!(ds.baseline.ends_with("baseline/indoor-5/panorama.ppm"));
        assert_eq!(ds.pipeline, DatasetPipeline::MockPreview);
    }

    #[test]
    fn load_calibration_dataset_has_config_and_metric_baseline() {
        let ds = load_dataset("calibration-wide").unwrap();
        assert_eq!(ds.pipeline, DatasetPipeline::CalibrationFit);
        assert!(ds.inputs.is_empty());
        assert!(ds
            .calibration_config
            .as_ref()
            .is_some_and(|p| p.ends_with("datasets/calibration-wide/calibration.json")));
        assert!(ds
            .baseline
            .ends_with("baseline/calibration/calibration-wide/fit.json"));
    }

    #[test]
    fn load_sequence_dataset_has_config_and_baseline_dir() {
        //
        let ds = load_dataset("sequence-timelapse-3f").unwrap();
        assert_eq!(ds.pipeline, DatasetPipeline::SequencePack);
        assert!(ds.sequence_config.as_ref().is_some());
        assert!(ds
            .baseline
            .ends_with("baseline/sequence/sequence-timelapse-3f"));
        assert!(ds
            .baseline_metrics
            .as_ref()
            .is_some_and(|p| p.ends_with("baseline/sequence/sequence-timelapse-3f/drift.json")));
    }

    /// Golden-dataset completeness: every category below has a committed
    /// dataset, detected with its intended pipeline.
    #[test]
    fn category_datasets_are_registered() {
        let names = list_datasets().unwrap();
        for required in [
            // multi-row (real-detector, two-axis rotation)
            "synthetic-photo-multirow",
            // fisheye/ultra-wide (equidistant solve gate)
            "synthetic-photo-fisheye",
            // dual-fisheye split
            "dual-fisheye-oneshot",
            // HDR brackets
            "final-quality-hdr-brackets",
            // moving subjects (deghost eval at scene scale)
            "final-quality-moving-subject",
            // patch retouch content gate
            "final-quality-patch-content",
            // huge/out-of-core spill
            "out-of-core-spill",
        ] {
            assert!(
                names.contains(&required.to_string()),
                "missing {required}: {names:?}"
            );
        }
        assert_eq!(
            load_dataset("synthetic-photo-fisheye").unwrap().pipeline,
            DatasetPipeline::FisheyeSolve
        );
        let dual = load_dataset("dual-fisheye-oneshot").unwrap();
        assert_eq!(dual.pipeline, DatasetPipeline::DualFisheyeSplit);
        // The committed expected eyes must not leak into the input list.
        assert_eq!(
            dual.inputs.len(),
            1,
            "dual-fisheye inputs: {:?}",
            dual.inputs
        );
        assert!(dual.inputs[0].ends_with("source.png"));
        assert_eq!(
            load_dataset("out-of-core-spill").unwrap().pipeline,
            DatasetPipeline::OutOfCoreRender
        );
    }
}
