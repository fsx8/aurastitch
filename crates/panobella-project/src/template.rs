//! Project templates: schema, migration from version 0, and conversion from and to
//! projects.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use panobella_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};
use serde::{Deserialize, Serialize};

use crate::{
    default_true, project_fs, ColorManagementSettingsV1, ControlPointAssistantSettingsV1,
    OutputSettingsV1, PanobellaProjectV1, PhotometricSettingsV1, ProjectOptimizeV1,
    RigTemplateSlotV1, RigTemplateV1, SequenceSettingsV1, StereoSettingsV1,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TemplateResponseCurveBehaviorV1 {
    #[serde(default = "default_true")]
    pub copy_assets: bool,
    #[serde(default = "default_true")]
    pub apply_lens_group_assignments: bool,
    #[serde(default = "default_true")]
    pub apply_image_assignments: bool,
}

impl Default for TemplateResponseCurveBehaviorV1 {
    fn default() -> Self {
        Self {
            copy_assets: true,
            apply_lens_group_assignments: true,
            apply_image_assignments: true,
        }
    }
}

impl PanobellaProjectV1 {
    /// Project -> template-settings conversion ("Save as Template"):
    /// everything carryable except the images themselves. Mirrors the CLI's
    /// `template new --from-project` (the desktop Save-as-Template shares
    /// this single implementation now).
    pub fn to_template_settings(&self) -> TemplateSettingsV1 {
        TemplateSettingsV1 {
            stitch_mode: self.stitch_mode,
            planar: self.planar.clone(),
            photometric: self.photometric.clone(),
            output: self.output.clone(),
            color_management: self.color_management.clone(),
            editor: self.editor.clone(),
            optimize: self.optimize.clone(),
            control_point_assistant: self.control_point_assistant.clone(),
            lens_groups: self.lens_groups.clone(),
            response_curves: self.response_curves.clone(),
            lens_group_response_curves: self.lens_group_response_curves.clone(),
            image_response_curves: self.image_response_curves.clone(),
            response_curve_behavior: Default::default(),
            image_camera_overrides: self
                .images
                .iter()
                .filter_map(|image| {
                    image
                        .camera_metadata_override
                        .clone()
                        .map(|value| (image.id, value))
                })
                .collect(),
            lens_group_camera_overrides: self.lens_group_camera_overrides.clone(),
            rig: self.rig.as_ref().map(|r| RigTemplateV1 {
                version: 1,
                name: r.name.clone(),
                slots: r
                    .slots
                    .iter()
                    .map(|s| RigTemplateSlotV1 {
                        id: s.id.clone(),
                        label: s.label.clone(),
                        rotation_rig_from_cam: s.rotation_rig_from_cam,
                        translation_rig: s.translation_rig,
                        match_glob: None,
                    })
                    .collect(),
                manifest_filename: "rig_manifest.json".to_string(),
                allow_partial: false,
            }),
            stereo: self.stereo.clone(),
            sequence: self.sequence.clone(),
        }
    }

    /// Serialize the project as a template document (images excluded).
    pub fn to_template_json(
        &self,
        name: &str,
        description: Option<String>,
    ) -> anyhow::Result<Vec<u8>> {
        let template = TemplateV1 {
            version: 1,
            app_version_min: String::new(),
            name: name.to_string(),
            description,
            created_at: panobella_metrics::now_rfc3339_utc().unwrap_or_default(),
            settings: self.to_template_settings(),
        };
        Ok(serde_json::to_vec_pretty(&template)?)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateV1 {
    pub version: u32,
    pub app_version_min: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub created_at: String,
    pub settings: TemplateSettingsV1,
}

// Legacy template schema used by early batch experiments.
// Kept solely for migration testing and backwards compatibility.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateV0 {
    #[serde(default)]
    pub version: u32, // = 0 (or missing)
    pub name: String,
    pub created_at: String,
    #[serde(default)]
    pub settings: TemplateSettingsV0,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TemplateSettingsV0 {
    #[serde(default)]
    pub photometric: PhotometricSettingsV1,
    #[serde(default)]
    pub output: OutputSettingsV1,
    #[serde(default)]
    pub editor: panobella_core::panorama::EditorState,
}

impl TemplateV0 {
    pub fn migrate_to_v1(self) -> TemplateV1 {
        TemplateV1 {
            version: 1,
            // Old templates did not encode app compatibility; allow all.
            app_version_min: "0.0.0".to_string(),
            name: self.name,
            description: None,
            created_at: self.created_at,
            settings: TemplateSettingsV1 {
                photometric: self.settings.photometric,
                output: self.settings.output,
                color_management: Default::default(),
                editor: self.settings.editor,
                stitch_mode: Default::default(),
                planar: Default::default(),
                optimize: None,
                control_point_assistant: Default::default(),
                lens_groups: Vec::new(),
                response_curves: Vec::new(),
                lens_group_response_curves: std::collections::BTreeMap::new(),
                image_response_curves: std::collections::BTreeMap::new(),
                response_curve_behavior: Default::default(),
                image_camera_overrides: BTreeMap::new(),
                lens_group_camera_overrides: BTreeMap::new(),
                rig: None,
                stereo: None,
                sequence: None,
            },
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TemplateSettingsV1 {
    #[serde(default)]
    pub photometric: PhotometricSettingsV1,
    #[serde(default)]
    pub output: OutputSettingsV1,
    #[serde(default)]
    pub color_management: ColorManagementSettingsV1,
    #[serde(default)]
    pub editor: panobella_core::panorama::EditorState,

    /// Stitching geometry mode (panorama vs planar/mosaic).
    #[serde(default)]
    pub stitch_mode: panobella_core::types::StitchMode,

    /// Settings for planar/mosaic mode.
    #[serde(default)]
    pub planar: panobella_core::mosaic::PlanarMosaicSettingsV1,
    #[serde(default)]
    pub optimize: Option<ProjectOptimizeV1>,
    /// Control point assistant defaults.
    #[serde(default)]
    pub control_point_assistant: ControlPointAssistantSettingsV1,
    #[serde(default)]
    pub lens_groups: Vec<panobella_core::lens::LensGroup>,
    #[serde(default)]
    pub response_curves: Vec<panobella_core::hdr::ResponseCurveAssetV1>,
    #[serde(default)]
    pub lens_group_response_curves: BTreeMap<String, panobella_core::hdr::ResponseCurveSelectionV1>,
    #[serde(default)]
    pub image_response_curves: BTreeMap<u32, panobella_core::hdr::ResponseCurveSelectionV1>,
    #[serde(default)]
    pub response_curve_behavior: TemplateResponseCurveBehaviorV1,
    #[serde(default)]
    pub image_camera_overrides: BTreeMap<u32, crate::camera_db::CameraMetadataOverrideV1>,
    #[serde(default)]
    pub lens_group_camera_overrides: BTreeMap<String, crate::camera_db::CameraMetadataOverrideV1>,
    /// Optional rig template.
    #[serde(default)]
    pub rig: Option<RigTemplateV1>,

    /// Optional stereoscopic workflow settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stereo: Option<StereoSettingsV1>,

    /// Optional sequence settings for repeatable stitching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sequence: Option<SequenceSettingsV1>,
}

impl TemplateSettingsV1 {
    fn selection_is_available_on_project(
        selection: &panobella_core::hdr::ResponseCurveSelectionV1,
        project: &PanobellaProjectV1,
    ) -> bool {
        match selection {
            panobella_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } => {
                project.response_curve_by_id(asset_id).is_some()
            }
            _ => true,
        }
    }

    pub fn apply_to_project(&self, project: &mut PanobellaProjectV1) {
        project.stitch_mode = self.stitch_mode;
        project.planar = self.planar.clone();
        project.photometric = self.photometric.clone();
        project.output = self.output.clone();
        project.color_management = self.color_management.clone();
        project.editor = self.editor.clone();
        // Optional settings apply only when the template actually specifies
        // them: recipes like "Fast preview" leave optimize/sequence/stereo
        // unset, and applying those as `None` would silently disable enabled
        // workflows in the target project.
        if self.optimize.is_some() {
            project.optimize = self.optimize.clone();
        }
        if self.sequence.is_some() {
            project.sequence = self.sequence.clone();
        }
        project.control_point_assistant = self.control_point_assistant.clone();
        project.lens_groups = self.lens_groups.clone();

        if self.response_curve_behavior.copy_assets {
            for curve in &self.response_curves {
                if let Some(existing) = project
                    .response_curves
                    .iter_mut()
                    .find(|c| c.id == curve.id)
                {
                    *existing = curve.clone();
                } else {
                    project.response_curves.push(curve.clone());
                }
            }
        }

        if self.response_curve_behavior.apply_lens_group_assignments {
            for (lens_group_id, selection) in &self.lens_group_response_curves {
                if matches!(
                    project.lens_group_response_curves.get(lens_group_id),
                    Some(existing) if existing.is_explicit() && existing != selection
                ) {
                    continue;
                }
                if Self::selection_is_available_on_project(selection, project) {
                    project
                        .lens_group_response_curves
                        .insert(lens_group_id.clone(), selection.clone());
                }
            }
        }

        if self.response_curve_behavior.apply_image_assignments {
            for (&image_id, selection) in &self.image_response_curves {
                if matches!(
                    project.image_response_curves.get(&image_id),
                    Some(existing) if existing.is_explicit() && existing != selection
                ) {
                    continue;
                }
                if Self::selection_is_available_on_project(selection, project) {
                    project
                        .image_response_curves
                        .insert(image_id, selection.clone());
                }
            }
        }

        for (image_id, override_value) in &self.image_camera_overrides {
            if let Some(image) = project.images.get_mut(*image_id as usize) {
                image.camera_metadata_override = Some(override_value.clone());
            }
        }
        if !self.lens_group_camera_overrides.is_empty() {
            project.lens_group_camera_overrides = self.lens_group_camera_overrides.clone();
        }
        if self.stereo.is_some() {
            project.stereo = self.stereo.clone();
        }
        project.normalize_for_save();
    }
}

impl TemplateV1 {
    /// A minimal valid "new empty project" template (Batch Builder wizard
    /// "Empty template" option): project
    /// settings only — no images, no control points, no rig. Every settings
    /// field carries its schema default, so projects generated from it are
    /// default-settings projects and pass `validate_basic` (the same
    /// validation `build_project_from_template` runs on generated jobs).
    ///
    /// `created_at` is a fixed epoch constant, not the wall clock: templates
    /// are deterministic artifacts (same rule as the other template fixtures).
    pub fn empty_default() -> Self {
        Self {
            version: 1,
            app_version_min: "0.0.0".to_string(),
            name: "empty".to_string(),
            description: Some("Empty project settings (no images, no control points).".to_string()),
            created_at: "1970-01-01T00:00:00Z".to_string(),
            settings: TemplateSettingsV1::default(),
        }
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read template {}", path.display()))?;

        // Version handling: prefer the v1 parse and only fall back to the v0
        // migration when the file really is v0-shaped. Sniffing
        // `version.unwrap_or(0)` alone would silently downgrade a v1 template
        // with a missing/mistyped version key through the lossy v0 migration.
        let v: serde_json::Value = serde_json::from_slice(&bytes)
            .with_context(|| format!("parse template {}", path.display()))?;
        let ver = v.get("version").and_then(|x| x.as_u64());
        match ver {
            Some(1) => serde_json::from_value(v)
                .with_context(|| format!("parse template v1 {}", path.display())),
            None | Some(0) => {
                // A v1-shaped file parses fine as v1 (defaults fill v1-only
                // fields); finish the implicit migration by bumping the
                // version. Otherwise it is a true v0 file: migrate lossily.
                if let Ok(mut t) = serde_json::from_value::<TemplateV1>(v.clone()) {
                    t.version = 1;
                    return Ok(t);
                }
                let t0: TemplateV0 = serde_json::from_value(v)
                    .with_context(|| format!("parse template v0 {}", path.display()))?;
                Ok(t0.migrate_to_v1())
            }
            Some(other) => anyhow::bail!("unsupported template version {other}"),
        }
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).context("serialize template")?;
        // Atomic write (temp file + rename) so a crash mid-save can never
        // leave a torn template: same durability the project save path uses.
        // Normalize a bare relative filename (empty parent) to the cwd like
        // the previous plain std::fs::write behavior.
        let path: std::borrow::Cow<'_, Path> = match path.parent() {
            Some(p) if p.as_os_str().is_empty() => {
                std::borrow::Cow::Owned(PathBuf::from(".").join(path))
            }
            _ => std::borrow::Cow::Borrowed(path),
        };
        project_fs::write_file_atomic(&path, &bytes, true)
            .with_context(|| format!("write template {}", path.display()))?;
        Ok(())
    }
}
