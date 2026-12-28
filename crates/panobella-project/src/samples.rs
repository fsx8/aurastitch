use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::{
    ImageRef, MaskRefV1, OutputSettingsV1, PanobellaProjectV1, PhotometricSettingsV1,
    ProjectImageV1,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleProjectKind {
    TutorialTiny,
    SmokeMaskTiny,
    SmokePatchTiny,
}

#[derive(Debug, Clone)]
pub struct WrittenSampleProject {
    pub kind: SampleProjectKind,
    pub dir: PathBuf,
    pub project_path: PathBuf,
    pub input_paths: Vec<PathBuf>,
    pub mask_paths: Vec<PathBuf>,
}

/// Build a fixture [`PanobellaProjectV1`] over pre-constructed images.
///
/// Single source of the ~30-field struct literal previously hand-copied at
/// 15+ sites across the workspace; every new project field automatically
/// picks up its default here instead of being missed in one copy.
#[doc(hidden)]
pub fn fixture_project(images: Vec<ProjectImageV1>) -> PanobellaProjectV1 {
    use crate::{EditorUiStateV1, MetadataPlacementSettingsV1, ProjectMetadataV1};
    PanobellaProjectV1 {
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
        photometric: crate::PhotometricSettingsV1::default(),
        output: crate::OutputSettingsV1::default(),
        color_management: crate::ColorManagementSettingsV1::default(),
        metadata: ProjectMetadataV1::default(),
        metadata_placement: MetadataPlacementSettingsV1::default(),
        editor: panobella_core::panorama::EditorState::default(),
        parallax: Default::default(),
        editor_ui: EditorUiStateV1::default(),
        straighten_constraints: None,
        stitch_params: None,
        camera_solution: None,
        seam_constraints: None,
    }
}

fn write_ppm_p3(
    path: &Path,
    w: u32,
    h: u32,
    mut f: impl FnMut(u32, u32) -> [u8; 3],
) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut out = String::new();
    out.push_str("P3\n");
    out.push_str(&format!("{} {}\n", w, h));
    out.push_str("255\n");
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = f(x, y);
            out.push_str(&format!("{r} {g} {b}\n"));
        }
    }
    std::fs::write(path, out.as_bytes()).with_context(|| format!("write {}", path.display()))?;
    Ok(())
}

fn build_control_points_identity(w: u32, h: u32) -> panobella_core::control_points::ControlPoints {
    let pts = vec![
        // corners + center-ish
        ([4.0, 4.0], [4.0, 4.0]),
        ([w as f64 - 5.0, 4.0], [w as f64 - 5.0, 4.0]),
        ([4.0, h as f64 - 5.0], [4.0, h as f64 - 5.0]),
        (
            [w as f64 - 5.0, h as f64 - 5.0],
            [w as f64 - 5.0, h as f64 - 5.0],
        ),
        (
            [w as f64 * 0.33, h as f64 * 0.42],
            [w as f64 * 0.33, h as f64 * 0.42],
        ),
        (
            [w as f64 * 0.66, h as f64 * 0.58],
            [w as f64 * 0.66, h as f64 * 0.58],
        ),
    ];
    let mut cps = Vec::new();
    for (idx, (pi, pj)) in pts.into_iter().enumerate() {
        cps.push(panobella_core::control_points::ControlPoint {
            id: Some(format!("cp{idx}")),
            image_i: 0,
            image_j: 1,
            point_i: pi,
            point_j: pj,
            enabled: Some(true),
            weight: Some(1.0),
        });
    }
    panobella_core::control_points::ControlPoints::V1(
        panobella_core::control_points::ControlPointsV1 {
            version: 1,
            points: cps,
        },
    )
}

pub fn write_sample_project(
    kind: SampleProjectKind,
    dir: &Path,
) -> anyhow::Result<WrittenSampleProject> {
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;

    let (w, h) = (96u32, 64u32);

    let img1 = dir.join("01.ppm");
    let img2 = dir.join("02.ppm");
    let mut mask_paths = Vec::new();

    match kind {
        SampleProjectKind::TutorialTiny => {
            // Identical images for predictable align/create.
            write_ppm_p3(&img1, w, h, |x, y| {
                let r = (x * 255 / (w - 1)) as u8;
                let g = (y * 255 / (h - 1)) as u8;
                let b = (((x ^ y) & 0xF) * 16) as u8;
                [r, g, b]
            })?;
            std::fs::copy(&img1, &img2)
                .with_context(|| format!("copy {} -> {}", img1.display(), img2.display()))?;
        }
        SampleProjectKind::SmokeMaskTiny => {
            // Two images with different color casts.
            write_ppm_p3(&img1, w, h, |x, y| {
                let r = (128 + (x * 127 / (w - 1))) as u8;
                let g = (y * 255 / (h - 1)) as u8;
                [r, g, 40]
            })?;
            write_ppm_p3(&img2, w, h, |x, y| {
                let b = (128 + (x * 127 / (w - 1))) as u8;
                let g = (y * 255 / (h - 1)) as u8;
                [40, g, b]
            })?;
        }
        SampleProjectKind::SmokePatchTiny => {
            // Strongly different images so a patch is obvious.
            write_ppm_p3(&img1, w, h, |_x, _y| [220, 60, 60])?;
            write_ppm_p3(&img2, w, h, |_x, _y| [60, 220, 60])?;
        }
    }

    let input_paths = vec![img1.clone(), img2.clone()];

    let images: Vec<ProjectImageV1> = input_paths
        .iter()
        .enumerate()
        .map(|(i, p)| ProjectImageV1 {
            id: i as u32,
            image: ImageRef {
                path: PathBuf::from(p.file_name().unwrap_or_default()),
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
        })
        .collect();

    let mut photometric = PhotometricSettingsV1 {
        localwarp: "off".to_string(),
        deghost: "off".to_string(),
        hole_fill: "off".to_string(),
        ..Default::default()
    };
    // Keep smoke runs quick.
    // Feather is the linear blend mode in the project schema.
    photometric.blend = "feather".to_string();
    photometric.multiband_levels = None;

    match kind {
        SampleProjectKind::TutorialTiny => {
            photometric.seam = "off".to_string();
        }
        SampleProjectKind::SmokeMaskTiny => {
            photometric.seam = "on".to_string();
            photometric.seam_mode = "simple".to_string();
            photometric.mask_behavior = "seam_only".to_string();
            photometric.seam_levels = 1;
        }
        SampleProjectKind::SmokePatchTiny => {
            photometric.seam = "off".to_string();
        }
    }

    let output = OutputSettingsV1 {
        format: "png".to_string(),
        ldr_profile: None,
        hdr_profile: None,
        colorspace: "srgb".to_string(),
        input_assume: "srgb".to_string(),
        stereo_layout: "separate".to_string(),
        dither: Default::default(),

        blend_planes: false,
        hdr_blend_planes: false,
    };

    let editor = panobella_core::panorama::EditorState {
        projection: panobella_core::types::Projection::Spherical,
        output_width: 192,
        output_height: 96,
        ..Default::default()
    };
    let control_points = Some(build_control_points_identity(w, h));

    let mut proj = PanobellaProjectV1 {
        images,
        photometric,
        output,
        editor,
        control_points,
        ..fixture_project(Vec::new())
    };

    if kind == SampleProjectKind::TutorialTiny {
        // Keep the offline tutorial project aligned with the built-in recipe.
        match crate::recipes::builtin_recipes()
            .into_iter()
            .find(|r| r.id == "tutorial_deterministic")
        {
            Some(recipe) => recipe.apply_to_project(&mut proj),
            None => anyhow::bail!("missing builtin recipe tutorial_deterministic"),
        }
    }

    if kind == SampleProjectKind::SmokeMaskTiny {
        // Exclude the left half of image 1 (id=1) so the seam strongly prefers image 0.
        let mut values = vec![0u8; (w as usize) * (h as usize) * 3];
        for y in 0..h {
            for x in 0..w {
                let i = ((y as usize) * (w as usize) + (x as usize)) * 3;
                let exclude = x < (w / 2);
                values[i] = if exclude { 255 } else { 0 }; // R=exclude
                values[i + 1] = 0;
                values[i + 2] = 0;
            }
        }
        let mask = panobella_core::render::MaskImage {
            width: w,
            height: h,
            values,
        };
        let mref: MaskRefV1 = crate::write_mask_asset_png(dir, 1, "sample", &mask)?;
        mask_paths.push(dir.join(&mref.path));
        proj.masks.insert(1, mref);
    }

    if kind == SampleProjectKind::SmokePatchTiny {
        let region = panobella_core::panorama::CropRect {
            x: 64,
            y: 32,
            width: 32,
            height: 24,
        };
        let mut patch = panobella_core::patch::Patch::new(
            "patch0".to_string(),
            "Green overlay".to_string(),
            region,
            panobella_core::patch::PatchSource::Image {
                image_id: 1,
                viewpoint_correction: false,
            },
        );
        patch.opacity = 1.0;
        patch.feather = 0.0;
        patch.priority = 10;
        proj.patches.push(patch);
    }

    proj.validate_basic()?;
    let project_path = dir.join("project.json");
    proj.save_json(&project_path)?;

    Ok(WrittenSampleProject {
        kind,
        dir: dir.to_path_buf(),
        project_path,
        input_paths,
        mask_paths,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_projects_write_and_load() {
        let tmp = tempfile::tempdir().unwrap();
        for kind in [
            SampleProjectKind::TutorialTiny,
            SampleProjectKind::SmokeMaskTiny,
            SampleProjectKind::SmokePatchTiny,
        ] {
            let out_dir = tmp.path().join(format!("k{:?}", kind));
            let written = write_sample_project(kind, &out_dir).unwrap();
            assert!(written.project_path.is_file());
            for p in &written.input_paths {
                assert!(p.is_file(), "missing {}", p.display());
            }
            let loaded = PanobellaProjectV1::load_json(&written.project_path).unwrap();
            loaded.validate_basic().unwrap();
        }
    }
}
