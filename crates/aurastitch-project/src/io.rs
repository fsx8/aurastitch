//! Loading, saving and migrating project files.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;
use aurastitch_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

use crate::camera_solution::{camera_solution_inputs_hash_impl, InputsHashRevision};
use crate::project::default_hash_algorithm;
use crate::{
    camera_solution_inputs_hash, project_fs, AuraProjectV1, ColorManagementSettingsV1,
    EditorUiStateV1, ImageRef, OutputSettingsV1, PhotometricSettingsV1, ProjectImageV1,
    ProjectMetadataV1,
};

/// Map legacy Phase-C stitch params onto the current photometric settings.
///
/// The legacy schema defaulted exposure compensation to OFF while the current
/// schema defaults it to ON, so a plain `PhotometricSettingsV1::default()`
/// migration would silently change rendered output; every legacy knob with a
/// current counterpart is carried over explicitly.
#[allow(clippy::field_reassign_with_default)] // migration mapping: each field derives from a match on the legacy value
fn photometric_from_legacy_stitch_params(
    legacy: &aurastitch_core::types::StitchParams,
) -> PhotometricSettingsV1 {
    use aurastitch_core::photometric::exposure::{ExposureCompStrength, ExposureMode};
    let mut photometric = PhotometricSettingsV1::default();
    photometric.exposure_comp = match legacy.exposure_comp.strength {
        ExposureCompStrength::Off => "off",
        ExposureCompStrength::Strong => "strong",
        ExposureCompStrength::On => "on",
    }
    .to_string();
    photometric.exposure_mode = match legacy.exposure_comp.mode {
        ExposureMode::Rgb => "rgb",
        ExposureMode::Scalar => "scalar",
    }
    .to_string();
    photometric.exposure_reference_id = legacy.exposure_comp.reference_image_idx;
    photometric.wb_kelvin = legacy.white_balance.kelvin;
    photometric.wb_tint = legacy.white_balance.tint;
    if let Some(v) = legacy.vignetting.as_ref() {
        photometric.vignetting_strength = if v.enabled { v.strength } else { 0.0 };
    }
    photometric
}

impl AuraProjectV1 {
    pub fn normalize_for_save(&mut self) {
        self.images.sort_by_key(|i| i.id);
        self.lens_profiles.sort_by(|a, b| a.id.cmp(&b.id));
        self.response_curves.sort_by(|a, b| a.id.cmp(&b.id));
        if self.photometric.blend == "linear" {
            self.photometric.blend = "feather".to_string();
        }
        if let Some(cp) = &mut self.control_points {
            // Canonicalize JSON output by re-serializing (stable struct field order).
            if let Ok(bytes) = serde_json::to_vec(cp) {
                if let Ok(v) =
                    serde_json::from_slice::<aurastitch_core::control_points::ControlPoints>(&bytes)
                {
                    *cp = v;
                }
            }
        }
    }

    pub fn load_json(path: &Path) -> anyhow::Result<Self> {
        let bytes = read_regular_file_up_to(path, MAX_DOCUMENT_BYTES)
            .with_context(|| format!("read project {}", path.display()))?;
        Self::parse_bytes(&bytes).map_err(|e| {
            // Restore the file-specific recovery hint on top of the shared
            // parse error (the path-independent parse_bytes cannot know it).
            let hint = crate::project_fs::recovery_suggestion_message(path);
            if hint.is_empty() {
                anyhow::anyhow!("{}: {e:#}", path.display())
            } else {
                anyhow::anyhow!("{}: {e:#}\n{hint}", path.display())
            }
        })
    }

    /// Parse + normalize project bytes WITHOUT a file path: the shared entry
    /// point for every consumer (CLI load_json, engine, daemon, batch), so
    /// the exif/source_metadata mirroring, metadata-placement refresh,
    /// validate_basic, and lens-binding sync applied by `load_json` are NOT
    /// skippable by a side door. The engine/daemon keep hashing the raw
    /// bytes themselves; this only replaces their bare `serde_json::
    /// from_slice` (which accepted version != 1, skipped lens re-sync and
    /// legacy migration — the same project could render differently between
    /// CLI/desktop and batch/engine).
    pub fn parse_bytes(bytes: &[u8]) -> anyhow::Result<Self> {
        // Try current v1 schema first. Keep the v1 parse error: if the file
        // later also fails the legacy fallback, reporting the v1 error is far
        // more actionable than a generic "file may be corrupt" legacy message.
        let v1_err = match serde_json::from_slice::<AuraProjectV1>(bytes) {
            Ok(mut p) => {
                for image in &mut p.images {
                    if image.source_metadata.is_none() {
                        image.source_metadata = image.exif.clone();
                    }
                    if image.exif.is_none() {
                        image.exif = image.source_metadata.clone();
                    }
                }
                crate::metadata_placement::refresh_project_metadata_placement(&mut p, None, false);
                p.validate_basic()?;
                // Best-effort sync of unlocked lens group bindings. This is deterministic because
                // the profile payloads are embedded in the project JSON.
                p.sync_lens_profile_bindings();
                // Update only a solution that was fresh under an old hash.
                // Stale solutions must still be recomputed after loading.
                if p.camera_solution.as_ref().is_some_and(|solution| {
                    solution.version == 2
                        && [
                            InputsHashRevision::WholeOptimize,
                            InputsHashRevision::NoLensMetadata,
                        ]
                        .iter()
                        .any(|&old| {
                            solution.inputs_hash == camera_solution_inputs_hash_impl(&p, old)
                        })
                }) {
                    let inputs_hash = camera_solution_inputs_hash(&p);
                    if let Some(solution) = &mut p.camera_solution {
                        solution.inputs_hash = inputs_hash;
                    }
                }
                return Ok(p);
            }
            Err(e) => e,
        };

        // Fall back to the legacy `aurastitch-core::project::ProjectV1` schema and migrate.
        // Historical note: this legacy schema originated during Phase C.
        match serde_json::from_slice::<aurastitch_core::project::ProjectV1>(bytes) {
            Ok(legacy) => {
                let p = AuraProjectV1::from_legacy_project_v1(&legacy);
                p.validate_basic()?;
                Ok(p)
            }
            Err(_) => {
                let base = format!(
                    "parse project (file may be corrupt or incomplete)\n\
                     v1 schema error: {v1_err}\nlegacy schema error: file is not a legacy project either"
                );
                Err(anyhow::anyhow!(base))
            }
        }
    }

    pub fn save_json(&self, path: &Path) -> anyhow::Result<()> {
        self.save_json_with_options(path, &project_fs::ProjectSaveOptions::default())
    }

    pub fn save_json_with_options(
        &self,
        path: &Path,
        opts: &project_fs::ProjectSaveOptions,
    ) -> anyhow::Result<()> {
        self.validate_basic()?;
        let mut cloned = self.clone();
        cloned.normalize_for_save();
        let bytes = serde_json::to_vec_pretty(&cloned)
            .with_context(|| format!("serialize project {}", path.display()))?;
        project_fs::save_project_bytes(path, &bytes, opts)
    }

    pub fn from_legacy_project_v1(legacy: &aurastitch_core::project::ProjectV1) -> Self {
        // Carry legacy HDR bracket structure onto the per-image fields instead
        // of dropping it silently: each bracket becomes a bracket_id group with
        // per-image exposure values, so HDR workflows survive the migration.
        let mut bracket_by_path: std::collections::BTreeMap<&std::path::Path, (String, f32)> =
            std::collections::BTreeMap::new();
        if let Some(brackets) = legacy.hdr_brackets.as_ref() {
            for (bi, bracket) in brackets.iter().enumerate() {
                let bracket_id = format!("bracket-{bi}");
                for (ii, img) in bracket.images.iter().enumerate() {
                    let ev = bracket.exposure_values.get(ii).copied().unwrap_or(1.0);
                    bracket_by_path.insert(img.as_path(), (bracket_id.clone(), ev));
                }
            }
        }
        let images = legacy
            .inputs
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (bracket_id, exposure_value) = bracket_by_path
                    .get(p.as_path())
                    .map(|(id, ev)| (Some(id.clone()), Some(*ev)))
                    .unwrap_or((None, None));
                let legacy_exposure_group = legacy
                    .stitch_params
                    .exposure_group_ids
                    .get(&(i as u32))
                    .cloned();
                let legacy_wb = legacy
                    .stitch_params
                    .per_image_white_balance
                    .get(&(i as u32));
                ProjectImageV1 {
                    id: i as u32,
                    image: ImageRef {
                        path: p.clone(),
                        content_hash: None,
                        hash_algorithm: default_hash_algorithm(),
                        hash_mtime: None,
                        hash_size: None,
                    },
                    exif: None,
                    source_metadata: None,
                    camera_metadata_override: None,
                    lens_group_id: None,
                    wb_group_id: None,
                    wb_kelvin_offset: legacy_wb.map(|w| w.kelvin_offset).unwrap_or(0),
                    wb_tint_offset: legacy_wb.map(|w| w.tint_offset).unwrap_or(0.0),
                    enabled: true,
                    viewpoint_correction: false,
                    priority: 0,
                    blend_priority: 100,
                    exposure_gain_rgb: None,
                    exposure_group_id: legacy_exposure_group,
                    bracket_id,
                    exposure_value,
                    embedded_lens_profile: None,
                }
            })
            .collect();

        AuraProjectV1 {
            version: 1,
            created_at: None,
            app_version: None,
            stitch_mode: aurastitch_core::types::StitchMode::Panorama,
            planar: Default::default(),
            images,
            lens_groups: Vec::new(),
            lens_group_camera_overrides: BTreeMap::new(),
            lens_profiles: Vec::new(),
            lens_profile_bindings: BTreeMap::new(),
            lens_db_decisions: std::collections::BTreeMap::new(),
            response_curves: Vec::new(),
            lens_group_response_curves: std::collections::BTreeMap::new(),
            image_response_curves: std::collections::BTreeMap::new(),
            optimize: None,
            sequence: None,
            control_points: legacy.stitch_params.control_points.clone(),
            masks: BTreeMap::new(),
            control_point_assistant: Default::default(),
            patches: Vec::new(),
            rig: None,
            stereo: None,
            photometric: photometric_from_legacy_stitch_params(&legacy.stitch_params),
            output: OutputSettingsV1::default(),
            color_management: ColorManagementSettingsV1::default(),
            metadata: ProjectMetadataV1::default(),
            metadata_placement: crate::metadata_placement::MetadataPlacementSettingsV1::default(),
            editor: aurastitch_core::panorama::EditorState {
                projection: legacy.stitch_params.projection,
                ..aurastitch_core::panorama::EditorState::default()
            },
            parallax: Default::default(),
            editor_ui: EditorUiStateV1::default(),
            stitch_params: Some(legacy.stitch_params.clone()),
            camera_solution: None,
            seam_constraints: None,
            straighten_constraints: None,
        }
    }
}
