use std::path::{Path, PathBuf};

use crate::v1::{Error, Result};

/// A loaded Panobella project.
#[derive(Debug, Clone)]
pub struct Project {
    path: PathBuf,
    inner: panobella_project::PanobellaProjectV1,
}

impl Project {
    /// Open a project JSON file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let inner = panobella_project::PanobellaProjectV1::load_json(&path)?;
        Ok(Self { path, inner })
    }

    /// Create a new project from image paths.
    ///
    /// This writes the project JSON to `project_path`.
    pub fn create_from_images(
        project_path: impl AsRef<Path>,
        image_paths: &[PathBuf],
    ) -> Result<Self> {
        let project_path = project_path.as_ref().to_path_buf();
        if image_paths.len() < 2 {
            return Err(Error::InvalidArgument(
                "at least 2 image paths are required".to_string(),
            ));
        }
        let images: Vec<panobella_project::ProjectImageV1> = image_paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (exif, embedded_lens_profile) =
                    panobella_core::input::summarize_input_metadata(p.as_path())
                        .unwrap_or((None, None));
                let source_metadata = exif.clone();
                // Resolve against the CWD and store project-dir-relative, so
                // the pipeline's project-dir resolution reads the same file
                // the caller named from any working directory (the AGENTS
                // "relativize image paths to the project dir" contract). The
                // project dir is the project FILE's parent.
                let project_dir = project_path
                    .parent()
                    .unwrap_or_else(|| std::path::Path::new("."));
                let stored_path = panobella_project::project_rel_path(project_dir, p.as_path());
                panobella_project::ProjectImageV1 {
                    id: i as u32,
                    image: panobella_project::ImageRef {
                        path: stored_path,
                        content_hash: None,
                        hash_algorithm: "sha256-first-1mb".to_string(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif,
                    source_metadata,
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
                    embedded_lens_profile,
                    unplaced: None,
                }
            })
            .collect();

        // Source (as-shot) white balance, like every other new-capture path.
        // Copying the EXIF Kelvin here applied it as an absolute adjustment
        // on top of the already white-balanced pixels (a warm cast).
        let photometric = panobella_project::PhotometricSettingsV1::for_new_capture();

        let project = panobella_project::PanobellaProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: Default::default(),
            planar: Default::default(),
            images,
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
            photometric,
            output: panobella_project::OutputSettingsV1::default(),
            color_management: panobella_project::ColorManagementSettingsV1::default(),
            metadata: panobella_project::ProjectMetadataV1::default(),
            metadata_placement: panobella_project::MetadataPlacementSettingsV1::default(),
            editor: panobella_core::panorama::EditorState::default(),
            parallax: Default::default(),
            editor_ui: panobella_project::EditorUiStateV1::default(),
            straighten_constraints: None,
            stitch_params: None,
            camera_solution: None,
            seam_constraints: None,
        };

        project
            .validate_basic()
            .map_err(|e| anyhow::anyhow!("project validation failed: {e}"))?;
        panobella_project::project_fs::write_file_atomic(
            &project_path,
            &serde_json::to_vec_pretty(&project).map_err(anyhow::Error::from)?,
            false,
        )?;

        Ok(Self {
            path: project_path,
            inner: project,
        })
    }

    /// Save the project JSON to disk.
    pub fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.inner).map_err(anyhow::Error::from)?;
        panobella_project::project_fs::write_file_atomic(&self.path, &bytes, false)?;
        Ok(())
    }

    /// Project file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Borrow the raw project model.
    pub fn model(&self) -> &panobella_project::PanobellaProjectV1 {
        &self.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_requires_two_images() {
        let td = tempfile::tempdir().unwrap();
        let p = td.path().join("p.json");
        let e = Project::create_from_images(&p, &[PathBuf::from("a.png")])
            .err()
            .unwrap();
        assert!(format!("{e}").contains("at least 2"));
    }

    /// Image paths are stored relative to the PROJECT dir (resolved against
    /// the caller's CWD), so the pipeline's project-dir resolution finds the
    /// same file regardless of the embedding process's working directory.
    #[test]
    fn create_relativizes_image_paths_against_project_dir() {
        let td = tempfile::tempdir().unwrap();
        let images_dir = td.path().join("imgs");
        std::fs::create_dir_all(&images_dir).unwrap();
        for name in ["a.png", "b.png"] {
            std::fs::write(images_dir.join(name), b"not-a-real-image").unwrap();
        }
        let project_dir = td.path().join("projects").join("set1");
        std::fs::create_dir_all(&project_dir).unwrap();
        let project_path = project_dir.join("project.json");

        // Absolute inputs: stored paths must resolve against the project dir.
        let project = Project::create_from_images(
            &project_path,
            &[images_dir.join("a.png"), images_dir.join("b.png")],
        )
        .unwrap();
        for img in &project.model().images {
            let resolved = project_dir.join(&img.image.path);
            assert!(
                resolved.exists(),
                "stored path {:?} must resolve against the project dir",
                img.image.path
            );
        }

        // CWD-relative inputs (CWD = <td>): same contract.
        let prev = std::env::current_dir().unwrap();
        std::env::set_current_dir(td.path()).unwrap();
        let project2 = project_path.with_file_name("project2.json");
        let rel = Project::create_from_images(
            &project2,
            &[PathBuf::from("imgs/a.png"), PathBuf::from("imgs/b.png")],
        );
        std::env::set_current_dir(prev).unwrap();
        let rel = rel.unwrap();
        for img in &rel.model().images {
            let resolved = project_dir.join(&img.image.path);
            assert!(
                resolved.exists(),
                "CWD-relative input must be re-based to the project dir, got {:?}",
                img.image.path
            );
        }
    }
}
