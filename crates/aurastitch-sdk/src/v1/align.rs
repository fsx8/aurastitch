use std::path::Path;

use crate::v1::{project::Project, Error, Result};

/// Alignment options.
#[derive(Debug, Clone)]
pub struct AlignOptions {
    pub ba_backend: aurastitch_core::ba_backend::BaBackend,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self {
            // Default to the real in-process solver (see RenderConfig): the
            // historical `Noop` default returned unoptimized poses.
            ba_backend: aurastitch_core::ba_backend::BaBackend::InProcess,
        }
    }
}

/// Alignment result.
#[derive(Debug, Clone)]
pub struct AlignmentResult {
    pub cameras: Vec<aurastitch_core::types::CameraPose>,
}

pub(crate) fn align_project(
    cache_dir: &Path,
    shared_cache: bool,
    project: &Project,
    opts: AlignOptions,
) -> Result<AlignmentResult> {
    let mut pipeline = aurastitch_pipeline::Pipeline::new(cache_dir.to_path_buf());
    if shared_cache {
        pipeline.cache.enable_shared_cache_mode();
    }
    let artifacts = pipeline
        .compute_alignment_artifacts(project.path(), project.model(), opts.ba_backend)
        .map_err(Error::Anyhow)?;
    Ok(AlignmentResult {
        cameras: artifacts.cameras,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn align_fixture_project() {
        let cache = tempfile::tempdir().unwrap();
        let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("aurastitch-tests/datasets/rig-preview-2x2");
        let project = Project::open(fixture_dir.join("project.json")).unwrap();
        let r = align_project(cache.path(), false, &project, AlignOptions::default()).unwrap();
        assert_eq!(r.cameras.len(), 4);
    }

    /// Render gate at the SDK boundary:
    /// aligning a multi-image project whose automatic alignment fails must
    /// return an actionable error instead of identity cameras.
    #[test]
    fn align_refuses_failed_auto_alignment() {
        let dir = tempfile::tempdir().unwrap();
        let job = dir.path().join("job");
        std::fs::create_dir_all(&job).unwrap();
        image::RgbaImage::from_pixel(32, 16, image::Rgba([200, 50, 10, 255]))
            .save(job.join("a.png"))
            .unwrap();
        image::RgbaImage::from_pixel(32, 16, image::Rgba([10, 200, 50, 255]))
            .save(job.join("b.png"))
            .unwrap();
        let mut project = aurastitch_project::fixture_project(Vec::new());
        for (id, name) in [(0u32, "a.png"), (1u32, "b.png")] {
            project.images.push(aurastitch_project::ProjectImageV1 {
                id,
                image: aurastitch_project::ImageRef {
                    path: job.join(name),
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
            });
        }
        project.editor.output_width = 64;
        project.editor.output_height = 32;
        let project_path = job.join("project.aurastitch.json");
        project.save_json(&project_path).unwrap();

        let cache = tempfile::tempdir().unwrap();
        let opened = Project::open(&project_path).unwrap();
        let err = align_project(cache.path(), false, &opened, AlignOptions::default())
            .expect_err("failed auto-alignment must surface as an error");
        let msg = match err {
            Error::Anyhow(anyhow_err) => format!("{anyhow_err:#}"),
            other => format!("{other:?}"),
        };
        assert!(
            msg.contains("render refused"),
            "SDK align must refuse with the gate diagnostic: {msg}"
        );
    }
}
