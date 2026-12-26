use std::{collections::BTreeMap, path::Path};

use anyhow::Context as _;
use aurastitch_core::input_guard::{read_regular_file_up_to, MAX_DOCUMENT_BYTES};

pub mod adapters;
pub mod annotations;
pub mod append;
pub mod camera_db;
mod control_point_assistant;
mod editor_ui;
pub mod external_tools;
pub mod factory_db;
pub mod global_db;
mod hashing;
pub mod hooks;
pub mod index_remap;
pub mod lens_db;
pub mod lens_profiles;
pub mod managed_config;
pub mod metadata_placement;
mod optimize;
mod output_settings;
mod paths;
mod photometric;
mod project;
pub mod project_fs;
pub mod ptgui_lens_db;
pub mod ptgui_mask;
pub mod ptgui_pose_bridge;
pub mod ptgui_project_writer;
pub mod recipes;
pub mod review;
mod rig;
pub mod samples;
mod seam_constraints;
mod sequence;
mod stereo;
mod template;

pub use recipes::RecipeV1;
pub use samples::{fixture_project, SampleProjectKind, WrittenSampleProject};

pub use camera_db::{
    load_or_create_global_camera_sensor_db, resolve_project_camera_metadata, seed_camera_sensor_db,
    CameraIdentityAliasV1, CameraMetadataOverrideV1, CameraSensorDbEntryV1, CameraSensorDbV1,
};
pub use control_point_assistant::{ControlPointAssistantSettingsV1, ExclusionRectV1};
pub use editor_ui::{
    DetailViewerModeV1, DetailViewerStateV1, EditorOverlayPrefsV1, EditorPostProcessStateV1,
    EditorPreviewModeV1, EditorUiStateV1,
};
pub use global_db::{default_camera_sensor_db_path, default_lens_db_path, default_user_config_dir};
pub use hashing::{
    compute_image_hash_first_1mb, compute_image_hash_full, compute_image_hash_v2,
    compute_mask_hash, image_mtime_key, is_known_image_hash_algorithm, record_image_hash_v2,
    refresh_image_hash_identities, write_mask_asset_png, ImageHashRefreshSummaryV1,
    HASH_ALGORITHM_FULL_V2, HASH_ALGORITHM_PREFIX_1MB_V1,
};
pub use index_remap::project_enabled_only;
pub use index_remap::remap_project_image_indices_inplace;
pub use lens_db::{
    apply_variant_to_lens_group, load_or_create_global_lens_db, LensDatabaseV1,
    LensDbAutoMatchOutcomeV1, LensDbCorpusItemV1, LensDbMatchQueryV1, LensDbProjectDecisionV1,
};
pub use managed_config::{
    default_global_config_dir, default_user_templates_dir, global_config_dir,
    load_managed_defaults, managed_defaults_search_paths, ManagedDefaultsLoad, ManagedDefaultsV1,
    ENV_GLOBAL_CONFIG_DIR, MANAGED_DEFAULTS_FILENAME, USER_TEMPLATES_DIRNAME,
};
pub use metadata_placement::{
    build_alignment_metadata_placement_config, refresh_project_metadata_placement,
    MetadataPlacementImageV1, MetadataPlacementModeV1, MetadataPlacementSettingsV1,
};
pub use optimize::ProjectOptimizeV1;
pub use output_settings::{
    ColorManagementSettingsV1, GpsMetadataV1, OutputSettingsV1, ProjectMetadataV1,
};
pub use paths::{project_rel_path, rebase_project_asset_paths};
pub use photometric::PhotometricSettingsV1;
pub use project::{AuraProjectV1, ImageRef, MaskRefV1, ProjectImageV1};
pub use rig::{ProjectRigV1, RigInstanceV1, RigSlotV1, RigTemplateSlotV1, RigTemplateV1};
pub use seam_constraints::{
    compute_seam_constraint_hash, load_seam_constraints_field, read_seam_constraint_asset_png,
    resample_seam_constraint_raster, write_seam_constraint_asset_png, SeamConstraintLayerRefV1,
    SeamConstraintRasterV1, SeamConstraintsV1,
};
pub use sequence::{
    SequenceAlignmentLockV1, SequenceCameraSeedV1, SequenceLockPolicyV1, SequenceSettingsV1,
};
pub use stereo::{StereoConvergenceV1, StereoSettingsV1};
pub use template::{
    TemplateResponseCurveBehaviorV1, TemplateSettingsV0, TemplateSettingsV1, TemplateV0, TemplateV1,
};

use project::default_hash_algorithm;

fn normalized_camera_model_key(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(make) = make.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(make.to_ascii_lowercase());
    }
    if let Some(model) = model.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(model.to_ascii_lowercase());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("::"))
    }
}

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

/// Fingerprint of everything a persisted camera solution was solved from:
/// canonical control points JSON, image ids/order, per-image content
/// identity (hash algorithm + digest), per-image lens-group
/// assignment, lens-group parameters,
/// viewpoint-correction flags, the `optimize` solve configuration
/// (self-calibration, fixed images, optimize toggles, grouping, viewpoint
/// axis), sequence pose locks/seeds, stereo settings, and metadata-placement
/// priors (all of these feed the bundle-adjustment solve, so editing any of
/// them must invalidate the stored poses). Consumers recompute this and
/// compare against `camera_solution.inputs_hash` to detect staleness.
///
/// The per-image identity is the `(hash_algorithm, content_hash)` pair: the
/// v1 prefix digest and the v2 full-content digest are different identities,
/// so the migration (re-hashing `sha256-first-1mb` images to
/// `sha256-full-v2` on load) invalidates stored solves exactly once, by
/// design. Images without a recorded content hash keep hashing their path
/// (and no algorithm term) so such projects keep their historical
/// fingerprint bytes.
///
/// Projects without lens groups derive them from the image metadata at solve
/// time, so there the metadata that shapes the groups is covered as well.
///
/// Not covered, deliberately: `seam_constraints` (seam-stage only, per its
/// own contract) and render/photometric settings that never feed the solve.
pub fn camera_solution_inputs_hash(project: &AuraProjectV1) -> String {
    camera_solution_inputs_hash_impl(project, InputsHashRevision::Current)
}

/// What the fingerprint covered when a stored solution was written. The
/// older forms exist to recognize solutions that were fresh under them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InputsHashRevision {
    /// The whole `optimize` block, vignetting settings included.
    WholeOptimize,
    /// Without the metadata that inferred lens groups come from.
    NoLensMetadata,
    Current,
}

fn camera_solution_inputs_hash_impl(
    project: &AuraProjectV1,
    revision: InputsHashRevision,
) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    match project.control_points.as_ref() {
        Some(cps) => {
            hasher.update(b"cps:");
            // ControlPoints serialization is canonical (struct field order,
            // Vec order) so the same set always hashes identically.
            hasher.update(serde_json::to_vec(cps).unwrap_or_else(|_| Vec::new()));
        }
        None => {
            hasher.update(b"cps:none");
        }
    }
    hasher.update(b";images:");
    for img in &project.images {
        hasher.update(img.id.to_le_bytes());
        hasher.update(b"=");
        match img.image.content_hash.as_deref() {
            Some(h) => {
                hasher.update(img.image.hash_algorithm.as_bytes());
                hasher.update(b"@");
                hasher.update(h.as_bytes());
            }
            None => hasher.update(img.image.path.to_string_lossy().as_bytes()),
        }
        hasher.update(b"=");
        // Per-image solve-affecting flags and lens-group assignment
        // (reassigning an image to another lens group changes the bearing
        // model it is solved with). The group id is delimiter-escaped: the
        // framing uses `=` and `;`, so an id containing either could
        // otherwise splice two distinct assignments into one identical
        // byte stream (ids without delimiters hash byte-identically to the
        // historical form, so existing fingerprints are untouched).
        hasher.update([u8::from(img.viewpoint_correction)]);
        match img.lens_group_id.as_deref() {
            Some(g) => hasher.update(escape_hash_field(g).as_bytes()),
            None => hasher.update(b"-"),
        }
        hasher.update(b";");
    }
    // Lens parameters shape the bearings the rotations were solved from.
    hasher.update(b";lens_groups:");
    hasher.update(serde_json::to_vec(&project.lens_groups).unwrap_or_else(|_| Vec::new()));
    if revision == InputsHashRevision::Current {
        if let Some(metadata) = inferred_lens_metadata_bytes(project) {
            hasher.update(b";lens_metadata:");
            hasher.update(metadata);
        }
    }
    // The optimize configuration selects the solve itself (self-calibration
    // modes re-solve lens+pose jointly, optimize_viewpoint switches to the
    // translation-capable V2 path, fixed images pin poses): a stored
    // rotation-only solution must never survive an edit here.
    hasher.update(b";optimize:");
    let optimize = if revision == InputsHashRevision::WholeOptimize {
        serde_json::to_vec(&project.optimize).unwrap_or_default()
    } else {
        geometry_optimize_bytes(project.optimize.as_ref())
    };
    hasher.update(optimize);
    // Level-in-second-pass bakes a world
    // rotation derived from the straighten constraints into the stored poses,
    // so the constraints must invalidate the stored solution while that mode
    // is enabled. Gated on the flag so default-off projects keep their
    // historical hash bytes (and their stored solutions) unchanged.
    if project
        .optimize
        .as_ref()
        .is_some_and(|o| o.level_second_pass)
    {
        hasher.update(b";straighten:");
        hasher.update(
            serde_json::to_vec(&project.straighten_constraints).unwrap_or_else(|_| Vec::new()),
        );
    } else if project.metadata_placement.level_from_lines {
        // Explicit constraints take precedence over automatic image lines.
        let has_constraints = project
            .straighten_constraints
            .as_ref()
            .is_some_and(|lines| !lines.is_empty());
        hasher.update(b";line_level_explicit_constraints:");
        hasher.update([u8::from(has_constraints)]);
    }
    // Sequence pose locks / alignment-camera seeds shape the same solve.
    hasher.update(b";sequence:");
    hasher.update(serde_json::to_vec(&project.sequence).unwrap_or_else(|_| Vec::new()));
    // Stereo and metadata placement feed initial poses / viewpoint images.
    hasher.update(b";stereo:");
    hasher.update(serde_json::to_vec(&project.stereo).unwrap_or_else(|_| Vec::new()));
    hasher.update(b";metadata_placement:");
    hasher.update(serde_json::to_vec(&project.metadata_placement).unwrap_or_else(|_| Vec::new()));
    hex::encode(hasher.finalize())
}

/// Escape the framing delimiters (`\`, `=`, `;`) in a free-form id hashed
/// into the camera-solution inputs fingerprint. Ids without delimiters
/// pass through unchanged (so historical hash bytes are preserved); the
/// backslash itself is escaped first so the encoding is injective.
fn escape_hash_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\e"),
            ';' => out.push_str("\\s"),
            _ => out.push(c),
        }
    }
    out
}

/// The metadata [`aurastitch_core::lens::grouping::infer_lens_groups`] reads:
/// lens and focal length pick the group, the field of view its starting
/// focal. `None` when the project has lens groups of its own or no such
/// metadata, which keeps the fingerprint of those projects as it was.
fn inferred_lens_metadata_bytes(project: &AuraProjectV1) -> Option<Vec<u8>> {
    if !project.lens_groups.is_empty() {
        return None;
    }
    let by_metadata = !project
        .optimize
        .as_ref()
        .is_some_and(|o| matches!(o.lens_grouping.as_str(), "single" | "dimensions"));
    let metadata: Vec<_> = project
        .images
        .iter()
        .map(|image| {
            // Loading a project fills an absent `exif` from the source
            // metadata; reading it the same way survives a save.
            let exif = image.exif.as_ref().or(image.source_metadata.as_ref())?;
            let lens = by_metadata
                .then(|| exif.lens_model.as_ref().map(|m| m.to_ascii_lowercase()))
                .flatten();
            let focal = by_metadata.then_some(exif.focal_length_mm).flatten();
            let fov = exif.fov_horiz_deg_35mm;
            (lens.is_some() || focal.is_some() || fov.is_some()).then_some((lens, focal, fov))
        })
        .collect();
    metadata
        .iter()
        .any(Option::is_some)
        .then(|| serde_json::to_vec(&metadata).unwrap_or_default())
}

fn geometry_optimize_bytes(optimize: Option<&ProjectOptimizeV1>) -> Vec<u8> {
    let Some(optimize) = optimize else {
        return b"null".to_vec();
    };
    let default = ProjectOptimizeV1::default();
    let mut geometry = optimize.clone();
    geometry.vignetting = default.vignetting.clone();
    geometry.vignetting_terms = default.vignetting_terms;
    geometry.vignetting_lambda = default.vignetting_lambda;
    geometry.vignetting_anchor_weight = default.vignetting_anchor_weight;
    geometry.vignetting_smoothness_weight = default.vignetting_smoothness_weight;
    geometry.vignetting_monotone_weight = default.vignetting_monotone_weight;
    geometry.vignetting_endlimit = default.vignetting_endlimit;
    geometry.vignetting_endlimit_weight = default.vignetting_endlimit_weight;
    let bytes = serde_json::to_vec(&geometry).unwrap_or_default();
    // Creating an optimizer section for vignetting alone is common. Its
    // geometry defaults match the absent section.
    if bytes == serde_json::to_vec(&default).unwrap_or_default() {
        b"null".to_vec()
    } else {
        bytes
    }
}

/// Build a camera solution for `project` from solved poses (one per image, in
/// `project.images` order). Returns `None` when the pose count does not match
/// the image count — the caller should simply skip persisting then.
pub fn build_camera_solution(
    project: &AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
) -> Option<aurastitch_core::observations::schema::ProjectCameraSolutionV1> {
    build_camera_solution_with_placement(project, cameras, solver, mean_reprojection_error_px, None)
}

/// [`build_camera_solution`] plus a deterministic metadata-placement
/// provenance summary (seeded priors + auto-level outcome) recorded on the
/// solution. Pass `None` for solves without metadata placement.
pub fn build_camera_solution_with_placement(
    project: &AuraProjectV1,
    cameras: &[aurastitch_core::types::CameraPose],
    solver: &str,
    mean_reprojection_error_px: f64,
    placement: Option<aurastitch_core::alignment::metadata_placement::MetadataPlacementSummary>,
) -> Option<aurastitch_core::observations::schema::ProjectCameraSolutionV1> {
    if cameras.len() != project.images.len() || project.images.is_empty() {
        return None;
    }
    let poses = project
        .images
        .iter()
        .zip(cameras.iter())
        .map(|(img, cam)| (img.id, cam.clone()))
        .collect::<std::collections::BTreeMap<_, _>>();
    Some(
        aurastitch_core::observations::schema::ProjectCameraSolutionV1 {
            // v2 = solver world frame is y-up (ADR-0011). v1 solutions carry
            // the pre-fix y-down frame and are rejected on reuse.
            version: 2,
            poses,
            inputs_hash: camera_solution_inputs_hash(project),
            mean_reprojection_error_px,
            solver: solver.to_string(),
            placement,
        },
    )
}

fn default_true() -> bool {
    true
}

impl AuraProjectV1 {
    pub fn response_curve_by_id(
        &self,
        id: &str,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        self.response_curves.iter().find(|curve| curve.id == id)
    }

    pub fn normalized_camera_model_key_for_image(&self, image_id: u32) -> Option<String> {
        let image = self.images.get(image_id as usize)?;
        normalized_camera_model_key(
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_make.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.make_name.as_deref())
                }),
            image
                .camera_metadata_override
                .as_ref()
                .and_then(|value| value.camera_model.as_deref())
                .or_else(|| {
                    image
                        .exif
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                })
                .or_else(|| {
                    image
                        .source_metadata
                        .as_ref()
                        .and_then(|exif| exif.model_name.as_deref())
                }),
        )
    }

    pub fn effective_response_curve_selection_for_image(
        &self,
        image_id: u32,
    ) -> aurastitch_core::hdr::ResponseCurveSelectionV1 {
        if let Some(selection) = self.image_response_curves.get(&image_id) {
            return selection.clone();
        }
        let lens_group_id = self
            .images
            .get(image_id as usize)
            .and_then(|image| image.lens_group_id.as_ref());
        if let Some(lens_group_id) = lens_group_id {
            if let Some(selection) = self.lens_group_response_curves.get(lens_group_id) {
                return selection.clone();
            }
        }
        aurastitch_core::hdr::ResponseCurveSelectionV1::Auto
    }

    pub fn effective_response_curve_asset_for_image(
        &self,
        image_id: u32,
    ) -> Option<&aurastitch_core::hdr::ResponseCurveAssetV1> {
        match self.effective_response_curve_selection_for_image(image_id) {
            aurastitch_core::hdr::ResponseCurveSelectionV1::Linear => None,
            aurastitch_core::hdr::ResponseCurveSelectionV1::Explicit { asset_id } => {
                self.response_curve_by_id(&asset_id)
            }
            aurastitch_core::hdr::ResponseCurveSelectionV1::Auto => self
                .normalized_camera_model_key_for_image(image_id)
                .and_then(|camera_model_key| {
                    self.response_curves.iter().find(|curve| {
                        curve.camera_model_key.as_deref() == Some(camera_model_key.as_str())
                    })
                }),
        }
    }

    pub fn estimate_response_curve_for_bracket_id(
        &self,
        project_dir: &Path,
        bracket_id: &str,
        source_label: Option<&str>,
        tool_version: &str,
    ) -> anyhow::Result<aurastitch_core::hdr::ResponseCurveEstimateV1> {
        let image_ids: Vec<u32> = self
            .images
            .iter()
            .filter(|image| image.bracket_id.as_deref() == Some(bracket_id))
            .map(|image| image.id)
            .collect();
        if image_ids.len() < 2 {
            anyhow::bail!(
                "bracket '{}' needs at least 2 images to estimate a response curve",
                bracket_id
            );
        }

        let mut images = Vec::with_capacity(image_ids.len());
        let mut exposure_values = Vec::with_capacity(image_ids.len());
        for image_id in &image_ids {
            let image = &self.images[*image_id as usize];
            let path = project_dir.join(&image.image.path);
            images.push(
                image::open(&path)
                    .with_context(|| format!("open bracket image {}", path.display()))?,
            );
            exposure_values.push(image.exposure_value.unwrap_or(1.0));
        }

        let mut camera_model_key: Option<String> = None;
        for &image_id in &image_ids {
            if let Some(key) = self.normalized_camera_model_key_for_image(image_id) {
                match camera_model_key.as_deref() {
                    None => camera_model_key = Some(key),
                    Some(existing) if existing == key => {}
                    Some(existing) => {
                        anyhow::bail!(
                            "bracket '{}' mixes camera models ('{}' vs '{}'); response-curve estimation requires a single camera model",
                            bracket_id,
                            existing,
                            key
                        );
                    }
                }
            }
        }
        let camera_model_key = camera_model_key.or_else(|| Some("unknown".to_string()));

        aurastitch_core::hdr::estimate_response_curve_from_bracketed_set(
            &images,
            &exposure_values,
            camera_model_key.as_deref(),
            source_label,
            tool_version,
        )
        .map_err(|err| anyhow::anyhow!(err.to_string()))
    }

    pub fn validate_basic(&self) -> anyhow::Result<()> {
        if self.version != 1 {
            anyhow::bail!(
                "unsupported project version {} (this build supports v1; downgrades are not supported)",
                self.version
            );
        }
        for (idx, img) in self.images.iter().enumerate() {
            let expected = idx as u32;
            if img.id != expected {
                anyhow::bail!(
                    "project images must be ordered with id == index; at index {idx} found id={} expected {expected}",
                    img.id
                );
            }
            if let Some(override_value) = img.camera_metadata_override.as_ref() {
                override_value
                    .validate_basic(&format!("images[{idx}].camera_metadata_override"))?;
            }
            // Blend Priority (`blendpriority`): the IPC/UI edit
            // surface accepts 0..=10000 (neutral 100; keeps the crossfade
            // share factor blend_priority/100 finite and bounded), so a
            // hand-edited project outside that range is rejected here for the
            // same contract. The field is schema-new, so no legacy project can
            // carry a value.
            if img.blend_priority > 10000 {
                anyhow::bail!(
                    "images[{idx}].blend_priority must be within 0..=10000 (neutral 100), got {}",
                    img.blend_priority
                );
            }
        }

        for (group_id, override_value) in &self.lens_group_camera_overrides {
            if group_id.trim().is_empty() {
                anyhow::bail!("lens_group_camera_overrides contains an empty lens group id key");
            }
            override_value.validate_basic(&format!("lens_group_camera_overrides[{group_id}]"))?;
        }

        if let Some(ref_id) = self.planar.reference_image_id {
            if (ref_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "planar.reference_image_id references unknown image id {ref_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }
        for id in self.masks.keys() {
            if (*id as usize) >= self.images.len() {
                if self.images.is_empty() {
                    anyhow::bail!("mask references unknown image id {id}; project has no images");
                }
                anyhow::bail!(
                    "mask references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
        }

        // Sequence settings.
        if let Some(seq) = self.sequence.as_ref() {
            if seq.enabled {
                if let Some(lock) = seq.alignment_lock.as_ref() {
                    if lock.version != 1 {
                        anyhow::bail!(
                            "unsupported sequence alignment lock version {}",
                            lock.version
                        );
                    }
                    if !lock.cameras.is_empty() && lock.cameras.len() != self.images.len() {
                        anyhow::bail!(
                            "sequence alignment lock camera count mismatch: lock={} project={}",
                            lock.cameras.len(),
                            self.images.len()
                        );
                    }
                    for &(a, b) in &lock.connected_pairs {
                        if (a as usize) >= self.images.len() || (b as usize) >= self.images.len() {
                            anyhow::bail!(
                                "sequence alignment lock connected_pairs references out-of-range image indices ({a}, {b}); valid range is 0..{}",
                                self.images.len().saturating_sub(1)
                            );
                        }
                    }
                }
            }
        }

        // Control point assistant settings.
        for (&id, rects) in &self.control_point_assistant.exclusion_rects {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "control_point_assistant.exclusion_rects references unknown image id {id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            for (idx, r) in rects.iter().enumerate() {
                if r.w == 0 || r.h == 0 {
                    anyhow::bail!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] has zero w/h"
                    );
                }
                let _ = r.x.checked_add(r.w).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] x+w overflows u32"
                    )
                })?;
                let _ = r.y.checked_add(r.h).ok_or_else(|| {
                    anyhow::anyhow!(
                        "control_point_assistant.exclusion_rects[{id}][{idx}] y+h overflows u32"
                    )
                })?;
            }
        }
        match self
            .control_point_assistant
            .sensitivity_preset
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "default" | "dark_low_texture" => {}
            other => anyhow::bail!(
                "unsupported control_point_assistant.sensitivity_preset='{other}' (expected default|dark_low_texture)"
            ),
        }
        if let Some(plugin_id) = self.control_point_assistant.generator_plugin.as_deref() {
            let plugin_id = plugin_id.trim();
            if plugin_id.is_empty() {
                anyhow::bail!(
                    "control_point_assistant.generator_plugin must not be empty when set"
                );
            }
            if !plugin_id.starts_with("cpgen:") {
                anyhow::bail!(
                    "unsupported control_point_assistant.generator_plugin='{plugin_id}' (expected cpgen:* plugin id)"
                );
            }
        }
        for (&id, placement) in &self.metadata_placement.images {
            if (id as usize) >= self.images.len() {
                anyhow::bail!(
                    "metadata_placement.images references unknown image id {id}; valid range is 0..{}",
                    self.images.len()
                );
            }
            if let Some(prior) = placement.prior.as_ref() {
                if prior.image_idx != id {
                    anyhow::bail!(
                        "metadata_placement.images[{id}].prior.image_idx={} must match the map key",
                        prior.image_idx
                    );
                }
            }
        }

        // Per-image viewpoint modes: keys are
        // image ids, same contract as masks/metadata_placement.images.
        if let Some(modes) = self
            .optimize
            .as_ref()
            .and_then(|o| o.viewpoint_modes.as_ref())
        {
            for &id in modes.keys() {
                if (id as usize) >= self.images.len() {
                    anyhow::bail!(
                        "optimize.viewpoint_modes references unknown image id {id}; valid range is 0..{}",
                        self.images.len()
                    );
                }
            }
        }

        for patch in &self.patches {
            match &patch.source {
                aurastitch_core::patch::PatchSource::Image { image_id, .. } => {
                    if (*image_id as usize) >= self.images.len() {
                        anyhow::bail!(
                            "patch '{}' references unknown image id {}; valid range is 0..{}",
                            patch.id,
                            image_id,
                            self.images.len().saturating_sub(1)
                        );
                    }
                }
                aurastitch_core::patch::PatchSource::Clone { .. } => {}
                aurastitch_core::patch::PatchSource::ExternalLayer {
                    rgb_path,
                    alpha_path,
                    encoding,
                    scale_num,
                    scale_den,
                    ..
                } => {
                    if rgb_path.as_os_str().is_empty() {
                        anyhow::bail!(
                            "patch '{}' external_layer.rgb_path must be non-empty",
                            patch.id
                        );
                    }
                    if let Some(ap) = alpha_path.as_ref() {
                        if ap.as_os_str().is_empty() {
                            anyhow::bail!(
                                "patch '{}' external_layer.alpha_path must be non-empty when present",
                                patch.id
                            );
                        }
                    }
                    if *scale_num == 0 || *scale_den == 0 {
                        anyhow::bail!(
                            "patch '{}' external_layer.scale_num/scale_den must be non-zero",
                            patch.id
                        );
                    }
                    match encoding.to_ascii_lowercase().as_str() {
                        "srgb" | "linear" => {}
                        other => anyhow::bail!(
                            "patch '{}' external_layer.encoding must be srgb|linear (got '{other}')",
                            patch.id
                        ),
                    }
                }
            }
        }

        if let Some(rig) = self.rig.as_ref() {
            rig.validate_basic(self.images.len())?;
        }

        if let Some(stereo) = self.stereo.as_ref() {
            stereo.validate_basic(self)?;
        }
        if self.editor.output_width == 0 {
            anyhow::bail!("editor output_width must be non-zero");
        }
        if self.editor.output_height == 0 {
            anyhow::bail!("editor output_height must be non-zero");
        }
        // Keep hand-edited / UI-written projects inside the range the CLI
        // advertises and the solvers support.
        if let Some(levels) = self.photometric.multiband_levels {
            if levels == 0 || levels > 8 {
                anyhow::bail!("photometric.multiband_levels must be within 1..=8, got {levels}");
            }
        }
        if self.photometric.seam_levels > 16 {
            anyhow::bail!(
                "photometric.seam_levels must be within 0..=16, got {}",
                self.photometric.seam_levels
            );
        }
        if self.photometric.seam_mincut_band > 256 {
            anyhow::bail!(
                "photometric.seam_mincut_band must be within 0..=256, got {}",
                self.photometric.seam_mincut_band
            );
        }
        // The value is a
        // NEGATIVE log2 downscale of the seam solve. Positive values are
        // meaningless here and rejected.
        if self.photometric.seam_precision > 0 {
            anyhow::bail!(
                "photometric.seam_precision must be <= 0 (negative log2 downscale of the seam solve, 0 = full resolution), got {}",
                self.photometric.seam_precision
            );
        }
        // Exposure-fusion sigma (slider 0..=1): zero would degenerate the
        // well-exposedness Gaussian (divide by zero), negatives are
        // meaningless, >1 leaves the slider range.
        if self.photometric.exposure_fusion_sigma <= 0.0
            || self.photometric.exposure_fusion_sigma > 1.0
        {
            anyhow::bail!(
                "photometric.exposure_fusion_sigma must be within 0 < sigma <= 1, got {}",
                self.photometric.exposure_fusion_sigma
            );
        }
        // Seam weights feed multiplicative cost factors: the min-cut edge
        // capacities (`base.lambda * smoothness_weight`, `(delta+0.01) *
        // smoothness_weight`) and the ICM cost mix are proportional to
        // them, so a negative value turns every capacity negative (the
        // graph cut silently degenerates in release and debug_assert!s in
        // debug) and rewards boundaries instead of penalizing them. Zero is
        // meaningful (disables the respective term); negatives are not.
        if self.photometric.seam_smoothness_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_smoothness_weight must be >= 0, got {}",
                self.photometric.seam_smoothness_weight
            );
        }
        if self.photometric.seam_priority_weight < 0.0 {
            anyhow::bail!(
                "photometric.seam_priority_weight must be >= 0, got {}",
                self.photometric.seam_priority_weight
            );
        }
        // Fusion-single is a fusion MODIFIER, not an independent blend mode:
        // without explicit exposure fusion it has nothing to modify. Explicit
        // `exposure_fusion = true` is required; auto-fusion
        // (`exposure_fusion_auto`, ADR-0012) alone does not activate it.
        if self.photometric.exposure_fusion_single && !self.photometric.exposure_fusion {
            anyhow::bail!(
                "photometric.exposure_fusion_single requires photometric.exposure_fusion = true \
                 (it modifies exposure fusion, it does not enable it)"
            );
        }
        if self.editor_ui.overlays.grid_density == 0 {
            anyhow::bail!("editor_ui.overlays.grid_density must be non-zero");
        }
        if !self.editor_ui.detail_viewer.zoom.is_finite()
            || self.editor_ui.detail_viewer.zoom <= 0.0
        {
            anyhow::bail!("editor_ui.detail_viewer.zoom must be finite and > 0");
        }

        self.editor_ui
            .annotations
            .validate_basic()
            .with_context(|| "invalid editor_ui.annotations".to_string())?;

        self.parallax
            .validate_basic()
            .map_err(|e| anyhow::anyhow!("invalid parallax settings: {e}"))?;

        match self.output.format.as_str() {
            "png" | "png16" | "jpg" | "jpeg" | "tiff16" | "tiff16f" | "tiff32f" | "exr" | "dng"
            | "jxl" | "jxl16" | "jp2" | "psd" | "psd16" | "psb" | "psb16" => {}
            other => anyhow::bail!("unsupported output.format={other}"),
        }

        // Blend planes are not available for DNG output. Rejected here so
        // project load/save, `validate`, batch, and the desktop flows all
        // surface the same clear error before any render starts.
        if self.output.blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }

        // HDR planes + merge-using: the HDR flag selects the float format of
        // the SAME `<stem>_exposure_<n>.tif` files, so the two flags are mutually
        // exclusive; the DNG gate is shared with the LDR flag; and the
        // merge-using selector is only meaningful when the HDR planes it
        // consumes are enabled and no bracket pre-merge is configured (the two
        // HDR arms are opposites: merge-then-blend collapses brackets into one
        // image per level before planes could ever form).
        if self.output.hdr_blend_planes && self.output.format.eq_ignore_ascii_case("dng") {
            anyhow::bail!(
                "output.hdr_blend_planes is not available for DNG output; \
                 use a TIFF-family output format instead"
            );
        }
        if self.output.blend_planes && self.output.hdr_blend_planes {
            anyhow::bail!(
                "output.blend_planes and output.hdr_blend_planes are mutually exclusive: \
                 they name the same <stem>_exposure_<n>.tif files in two formats; pick one"
            );
        }
        if self.photometric.hdr_merge_using.is_some() {
            if !self.output.hdr_blend_planes {
                anyhow::bail!(
                    "photometric.hdr_merge_using requires output.hdr_blend_planes: \
                     there are no HDR blend planes to merge"
                );
            }
            if self.photometric.hdr_workflow != aurastitch_core::hdr::HdrWorkflow::None {
                anyhow::bail!(
                    "photometric.hdr_merge_using (blend-then-merge) conflicts with \
                     photometric.hdr_workflow={:?} (merge-then-blend): the brackets would be \
                     merged into single images before blend planes could form",
                    self.photometric.hdr_workflow
                );
            }
        }

        // Output color settings. These fields are optional for migration/backwards-compat.
        if let Some(p) = self.output.ldr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !aurastitch_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.ldr_profile={}", p);
            }
        }
        if let Some(p) = self.output.hdr_profile.as_deref() {
            let p = p.trim().to_ascii_lowercase().replace('-', "_");
            if !aurastitch_core::color::supported_output_profiles()
                .iter()
                .any(|&x| x == p)
            {
                anyhow::bail!("unsupported output.hdr_profile={}", p);
            }
            if p != "auto"
                && p != "linear"
                && p != "linear_display_p3"
                && p != "linear_rec2020"
                && p != "aces_cg"
                && p != "aces2065_1"
            {
                anyhow::bail!(
                    "output.hdr_profile={} must be auto or a linear profile (linear|linear_display_p3|linear_rec2020|aces_cg|aces2065_1)",
                    p
                );
            }
        }

        match self.output.colorspace.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.colorspace={other}"),
        }
        match self.output.input_assume.as_str() {
            "srgb" | "linear" => {}
            other => anyhow::bail!("unsupported output.input_assume={other}"),
        }

        if let Some(gps) = self.metadata.gps.as_ref() {
            if !gps.lat_deg.is_finite() || gps.lat_deg < -90.0 || gps.lat_deg > 90.0 {
                anyhow::bail!("metadata.gps.lat_deg must be finite and within [-90,90]");
            }
            if !gps.lon_deg.is_finite() || gps.lon_deg < -180.0 || gps.lon_deg > 180.0 {
                anyhow::bail!("metadata.gps.lon_deg must be finite and within [-180,180]");
            }
            if let Some(alt) = gps.alt_m {
                if !alt.is_finite() {
                    anyhow::bail!("metadata.gps.alt_m must be finite");
                }
            }
        }
        for (name, v) in [
            ("heading_deg", self.metadata.heading_deg),
            ("pitch_deg", self.metadata.pitch_deg),
            ("roll_deg", self.metadata.roll_deg),
        ] {
            if let Some(x) = v {
                if !x.is_finite() {
                    anyhow::bail!("metadata.{name} must be finite");
                }
            }
        }
        match self.photometric.seam_mode.as_str() {
            // Built-in/UX aliases.
            "simple" | "graphcut" => {}
            // Plugin IDs: allow explicit seam plugin identifiers.
            other if other.trim().starts_with("seam:") => {}
            other => anyhow::bail!("unsupported photometric.seam_mode={other}"),
        }
        match self.photometric.blend.as_str() {
            // "linear" is a legacy alias for feather blending.
            "feather" | "linear" | "multiband" => {}
            // Opt-in gradient-domain seam corrector (in-memory RGBA8 render
            // path only).
            "gradient" => {}
            // Plugin blend adapters.
            other if other.trim().starts_with("blend:") => {}
            other => anyhow::bail!("unsupported photometric.blend={other}"),
        }
        match self.photometric.mask_behavior.as_str() {
            "transparent" | "seam_only" => {}
            other => anyhow::bail!("unsupported photometric.mask_behavior={other}"),
        }
        match self.photometric.localwarp.as_str() {
            "off" | "mesh" => {}
            other => anyhow::bail!("unsupported photometric.localwarp={other}"),
        }
        match self.photometric.flow_algo.as_str() {
            "block" | "block-v1" => {}
            other => anyhow::bail!("unsupported photometric.flow_algo={other}"),
        }
        match self.photometric.deghost.as_str() {
            "off" | "on" | "auto" => {}
            other => anyhow::bail!("unsupported photometric.deghost={other}"),
        }
        match self.photometric.deghost_preset.as_str() {
            "custom" | "crowds" | "foliage" | "waves" => {}
            other => anyhow::bail!("unsupported photometric.deghost_preset={other}"),
        }
        match self.photometric.deghost_mode.as_str() {
            "soft" | "hard" => {}
            other => anyhow::bail!("unsupported photometric.deghost_mode={other}"),
        }
        match self.photometric.hole_fill.as_str() {
            "off" | "diffuse" => {}
            other => anyhow::bail!("unsupported photometric.hole_fill={other}"),
        }

        crate::lens_profiles::validate_profile_set(&self.lens_profiles)?;
        for (gid, b) in &self.lens_profile_bindings {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings contains empty lens group id key");
            }
            if b.profile_id.trim().is_empty() {
                anyhow::bail!("lens_profile_bindings[{gid}] profile_id must be non-empty");
            }
        }
        for (gid, decision) in &self.lens_db_decisions {
            if gid.trim().is_empty() {
                anyhow::bail!("lens_db_decisions contains empty lens group id key");
            }
            decision.validate_basic(&format!("lens_db_decisions[{gid}]"))?;
        }

        let mut seen_curve_ids = std::collections::BTreeSet::new();
        let mut seen_camera_model_keys = std::collections::BTreeSet::new();
        for curve in &self.response_curves {
            curve.validate_basic()?;
            if !seen_curve_ids.insert(curve.id.clone()) {
                anyhow::bail!("duplicate response curve id '{}'", curve.id);
            }
            if let Some(camera_model_key) = curve.camera_model_key.as_ref() {
                if !seen_camera_model_keys.insert(camera_model_key.clone()) {
                    anyhow::bail!(
                        "duplicate response curve camera_model_key '{}' (v1 supports one curve per camera model)",
                        camera_model_key
                    );
                }
            }
        }
        for (lens_group_id, selection) in &self.lens_group_response_curves {
            if lens_group_id.trim().is_empty() {
                anyhow::bail!("lens_group_response_curves contains an empty lens group id key");
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "lens_group_response_curves[{lens_group_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }
        for (&image_id, selection) in &self.image_response_curves {
            if (image_id as usize) >= self.images.len() {
                anyhow::bail!(
                    "image_response_curves references unknown image id {image_id}; valid range is 0..{}",
                    self.images.len().saturating_sub(1)
                );
            }
            if let Some(asset_id) = selection.explicit_asset_id() {
                if self.response_curve_by_id(asset_id).is_none() {
                    anyhow::bail!(
                        "image_response_curves[{image_id}] references unknown response curve '{asset_id}'"
                    );
                }
            }
        }

        // Lens group rolling shutter guardrails.
        for g in &self.lens_groups {
            if g.id.trim().is_empty() {
                anyhow::bail!("lens group id must be non-empty");
            }
            if let Some(rs) = g.rolling_shutter {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be finite",
                        g.id
                    );
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "lens_groups[{}].rolling_shutter parameters must be within +/-{max} rad",
                        g.id
                    );
                }
            }
        }

        if let Some(opt) = self.optimize.as_ref() {
            if let Some(rs) = opt.rolling_shutter_default {
                if !(rs.yaw_rad.is_finite() && rs.pitch_rad.is_finite() && rs.roll_rad.is_finite())
                {
                    anyhow::bail!("optimize.rolling_shutter_default parameters must be finite");
                }
                let max = 0.5f64;
                if rs.yaw_rad.abs() > max || rs.pitch_rad.abs() > max || rs.roll_rad.abs() > max {
                    anyhow::bail!(
                        "optimize.rolling_shutter_default parameters must be within +/-{max} rad"
                    );
                }
            }
        }
        Ok(())
    }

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

    /// Clear the solved alignment ("Reset alignment"): the stored
    /// camera solution is dropped (the project returns to its pre-align
    /// placement); control points are kept. Undo participates via the
    /// caller's edit-response flow.
    pub fn reset_alignment(&mut self) {
        self.camera_solution = None;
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

    /// Re-apply any *unlocked* lens profile bindings.
    ///
    /// This is intentionally best-effort: missing lens groups or missing profiles are left as-is.
    pub fn sync_lens_profile_bindings(&mut self) {
        let by_id = crate::lens_profiles::index_profiles_by_id(&self.lens_profiles);
        for (gid, binding) in self.lens_profile_bindings.clone() {
            if binding.locked {
                continue;
            }
            let Some(profile) = by_id.get(binding.profile_id.as_str()).copied() else {
                continue;
            };
            let Ok(h) = profile.payload_hash() else {
                continue;
            };
            if binding.applied_payload_hash.as_deref() == Some(h.as_str()) {
                continue;
            }
            let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == gid) else {
                continue;
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                g,
                profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            if let Some(b) = self.lens_profile_bindings.get_mut(&gid) {
                b.applied_payload_hash = Some(h);
            }
        }
    }

    pub fn lens_profile_by_id(&self, id: &str) -> Option<&crate::lens_profiles::LensProfileV1> {
        self.lens_profiles.iter().find(|p| p.id == id)
    }

    pub fn add_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        if self.lens_profiles.iter().any(|p| p.id == profile.id) {
            anyhow::bail!("lens profile already exists: {}", profile.id);
        }
        self.lens_profiles.push(profile);
        self.normalize_for_save();
        Ok(())
    }

    pub fn update_lens_profile(
        &mut self,
        profile: crate::lens_profiles::LensProfileV1,
    ) -> anyhow::Result<()> {
        profile.validate_basic()?;
        let Some(slot) = self.lens_profiles.iter_mut().find(|p| p.id == profile.id) else {
            anyhow::bail!("lens profile not found: {}", profile.id);
        };
        *slot = profile;
        // Keep unlocked groups in sync.
        self.sync_lens_profile_bindings();
        self.normalize_for_save();
        Ok(())
    }

    pub fn remove_lens_profile(&mut self, profile_id: &str) -> bool {
        let before = self.lens_profiles.len();
        self.lens_profiles.retain(|p| p.id != profile_id);
        before != self.lens_profiles.len()
    }

    pub fn apply_lens_profile_to_group(
        &mut self,
        lens_group_id: &str,
        profile_id: &str,
        locked: bool,
        opts: crate::lens_profiles::ApplyLensProfileOptions,
    ) -> anyhow::Result<()> {
        let Some(p) = self.lens_profile_by_id(profile_id).cloned() else {
            anyhow::bail!("lens profile not found: {profile_id}");
        };
        let Some(g) = self.lens_groups.iter_mut().find(|g| g.id == lens_group_id) else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_profiles::apply_profile_to_lens_group(g, &p, opts);
        let hash = p.payload_hash()?;
        self.lens_profile_bindings.insert(
            lens_group_id.to_string(),
            crate::lens_profiles::LensGroupProfileBindingV1 {
                profile_id: profile_id.to_string(),
                locked,
                applied_payload_hash: Some(hash),
            },
        );
        Ok(())
    }

    pub fn reapply_lens_profile_bindings(
        &mut self,
        lens_group_ids: &[String],
    ) -> anyhow::Result<()> {
        for lens_group_id in lens_group_ids {
            let Some(binding) = self.lens_profile_bindings.get(lens_group_id).cloned() else {
                anyhow::bail!("lens profile binding not found: {lens_group_id}");
            };
            let Some(profile) = self.lens_profile_by_id(&binding.profile_id).cloned() else {
                anyhow::bail!("lens profile not found: {}", binding.profile_id);
            };
            let Some(group) = self
                .lens_groups
                .iter_mut()
                .find(|group| group.id == *lens_group_id)
            else {
                anyhow::bail!("lens group not found: {lens_group_id}");
            };
            crate::lens_profiles::apply_profile_to_lens_group(
                group,
                &profile,
                crate::lens_profiles::ApplyLensProfileOptions::default(),
            );
            let hash = profile.payload_hash()?;
            self.lens_profile_bindings.insert(
                lens_group_id.clone(),
                crate::lens_profiles::LensGroupProfileBindingV1 {
                    profile_id: binding.profile_id,
                    locked: binding.locked,
                    applied_payload_hash: Some(hash),
                },
            );
        }
        Ok(())
    }

    pub fn lens_db_query_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Option<crate::lens_db::LensDbMatchQueryV1>> {
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        Ok(queries.into_iter().next())
    }

    pub fn lens_db_queries_for_group(
        &self,
        lens_group_id: &str,
    ) -> anyhow::Result<Vec<crate::lens_db::LensDbMatchQueryV1>> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let mut query_entries = self
            .images
            .iter()
            .filter(|image| image.lens_group_id.as_deref() == Some(lens_group_id))
            .filter_map(|image| {
                image
                    .exif
                    .as_ref()
                    .or(image.source_metadata.as_ref())
                    .map(crate::lens_db::LensDbMatchQueryV1::from_exif)
            })
            .collect::<Vec<_>>();
        query_entries.sort_by(|a, b| {
            lens_db_query_specificity(a)
                .cmp(&lens_db_query_specificity(b))
                .reverse()
                .then_with(|| {
                    serde_json::to_string(a)
                        .unwrap_or_default()
                        .cmp(&serde_json::to_string(b).unwrap_or_default())
                })
        });
        query_entries.dedup();
        Ok(query_entries)
    }

    pub fn lens_db_group_has_mixed_queries(&self, lens_group_id: &str) -> anyhow::Result<bool> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len() > 1)
    }

    pub fn lens_db_query_count_for_group(&self, lens_group_id: &str) -> anyhow::Result<usize> {
        Ok(self.lens_db_queries_for_group(lens_group_id)?.len())
    }

    pub fn auto_match_lens_group_from_db(
        &self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
    ) -> anyhow::Result<crate::lens_db::LensDbAutoMatchOutcomeV1> {
        // Consult the merged user+factory view (see
        // [`crate::factory_db`]): bundled factory lens profiles fill the
        // gaps, while user entries override factory entries on identity-key
        // conflict so lookups for user DBs behave exactly as before. The
        // match candidates carry payload hashes of this merged view, and
        // [`Self::apply_lens_db_match_to_group`] re-validates against the
        // same view, so matches and applies stay consistent.
        let db = &crate::factory_db::merged_lens_db(db);
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        if queries.is_empty() {
            return db.auto_match(&crate::lens_db::LensDbMatchQueryV1::default());
        }

        #[derive(Clone)]
        struct AggregateCandidate {
            candidate: crate::lens_db::LensDbMatchCandidateV1,
            aggregate_score: i32,
            compatible_queries: usize,
        }

        let mut aggregate = BTreeMap::<(String, String), AggregateCandidate>::new();
        for query in &queries {
            for entry in &db.entries {
                for variant in &entry.variants {
                    let Some(candidate) = db.match_candidate_for_query(
                        entry.stable_id.as_str(),
                        variant.stable_id.as_str(),
                        query,
                    )?
                    else {
                        continue;
                    };
                    let key = (
                        candidate.entry_stable_id.clone(),
                        candidate.variant_stable_id.clone(),
                    );
                    aggregate
                        .entry(key)
                        .and_modify(|value| {
                            value.aggregate_score += candidate.score.total_score;
                            value.compatible_queries += 1;
                            if candidate.score.total_score > value.candidate.score.total_score {
                                value.candidate = candidate.clone();
                            }
                        })
                        .or_insert(AggregateCandidate {
                            aggregate_score: candidate.score.total_score,
                            candidate,
                            compatible_queries: 1,
                        });
                }
            }
        }

        let mut compatible = aggregate
            .into_values()
            .filter(|value| value.compatible_queries == queries.len())
            .collect::<Vec<_>>();
        compatible.sort_by(|a, b| {
            b.aggregate_score
                .cmp(&a.aggregate_score)
                .then_with(|| {
                    a.candidate
                        .entry_stable_id
                        .cmp(&b.candidate.entry_stable_id)
                })
                .then_with(|| {
                    a.candidate
                        .variant_stable_id
                        .cmp(&b.candidate.variant_stable_id)
                })
        });

        if compatible.is_empty() {
            if queries.len() == 1 {
                return db.auto_match(&queries[0]);
            }
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(
                crate::lens_db::LensDbNoMatchV1 {
                    query: queries[0].clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::NoCompatibleEntries,
                    guidance: vec![
                        format!(
                            "Lens group '{lens_group_id}' contains mixed focal/orientation metadata across {} images.",
                            queries.len()
                        ),
                        "Split the lens group or choose a lens DB variant manually; AuraStitch will not auto-apply an incompatible shared profile.".to_string(),
                    ],
                },
            ));
        }

        if compatible.len() > 1 && compatible[0].aggregate_score == compatible[1].aggregate_score {
            return Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(
                crate::lens_db::LensDbAmbiguousMatchV1 {
                    query: queries[0].clone(),
                    candidates: compatible.into_iter().map(|value| value.candidate).collect(),
                    guidance: vec![
                        "Multiple lens DB variants matched the full lens-group metadata equally well.".to_string(),
                        "Choose one explicitly to keep the applied group profile deterministic.".to_string(),
                    ],
                },
            ));
        }

        let best = compatible.remove(0);
        Ok(crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(
            crate::lens_db::LensDbResolvedMatchV1 {
                candidate: best.candidate,
                alternatives: compatible
                    .into_iter()
                    .map(|value| value.candidate)
                    .collect(),
            },
        ))
    }

    pub fn lens_db_compatibility_corpus(
        &self,
        project_id: &str,
    ) -> Vec<crate::lens_db::LensDbCorpusItemV1> {
        let mut items = Vec::new();
        for image in &self.images {
            let Some(lens_group_id) = image.lens_group_id.as_ref() else {
                continue;
            };
            let Some(exif) = image.exif.as_ref().or(image.source_metadata.as_ref()) else {
                continue;
            };
            items.push(crate::lens_db::LensDbCorpusItemV1 {
                project_id: project_id.to_string(),
                lens_group_id: lens_group_id.clone(),
                image_ids: vec![image.id],
                query: crate::lens_db::LensDbMatchQueryV1::from_exif(exif),
            });
        }
        items
    }

    pub fn apply_lens_db_match_to_group(
        &mut self,
        lens_group_id: &str,
        db: &crate::lens_db::LensDatabaseV1,
        resolved: &crate::lens_db::LensDbResolvedMatchV1,
        target_image_size: Option<(u32, u32)>,
    ) -> anyhow::Result<()> {
        // Same merged view as `auto_match_lens_group_from_db` (see
        // [`crate::factory_db`]): factory matches resolve and re-validate
        // against the merged DB, user entries still override factory entries.
        let db = &crate::factory_db::merged_lens_db(db);
        // Check the resolved match against EVERY image in the group: for a
        // mixed-EXIF group the first query alone can be stale-compatible while
        // other group members match a different lens.
        let queries = self.lens_db_queries_for_group(lens_group_id)?;
        let matches_resolved = |outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1| match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(o) => {
                o.candidate.entry_stable_id == resolved.candidate.entry_stable_id
                    && o.candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    || o.alternatives.iter().any(|candidate| {
                        candidate.entry_stable_id == resolved.candidate.entry_stable_id
                            && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                    })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(o) => {
                o.candidates.iter().any(|candidate| {
                    candidate.entry_stable_id == resolved.candidate.entry_stable_id
                        && candidate.variant_stable_id == resolved.candidate.variant_stable_id
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(_) => false,
        };
        // No EXIF at all (empty query list) leaves the payload-hash checks
        // below as the only staleness guard.
        for query in &queries {
            if !matches_resolved(&db.auto_match(query)?) {
                anyhow::bail!(
                    "lens DB match is no longer compatible with the current project metadata; rebuild the match preview before applying"
                );
            }
        }

        let (entry, variant) = db
            .find_variant(
                resolved.candidate.entry_stable_id.as_str(),
                resolved.candidate.variant_stable_id.as_str(),
            )
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "lens DB variant not found: {}/{}",
                    resolved.candidate.entry_stable_id,
                    resolved.candidate.variant_stable_id
                )
            })?;
        if entry.payload_hash()? != resolved.candidate.entry_payload_hash {
            anyhow::bail!(
                "lens DB entry payload changed; rebuild the match preview before applying"
            );
        }
        if variant.payload_hash()? != resolved.candidate.variant_payload_hash {
            anyhow::bail!(
                "lens DB variant payload changed; rebuild the match preview before applying"
            );
        }

        let Some(group) = self
            .lens_groups
            .iter_mut()
            .find(|group| group.id == lens_group_id)
        else {
            anyhow::bail!("lens group not found: {lens_group_id}");
        };
        crate::lens_db::apply_variant_to_lens_group(group, variant, target_image_size);
        self.lens_db_decisions.insert(
            lens_group_id.to_string(),
            crate::lens_db::LensDbProjectDecisionV1::Matched(resolved.clone()),
        );
        Ok(())
    }

    pub fn record_lens_db_no_match_for_group(
        &mut self,
        lens_group_id: &str,
        outcome: &crate::lens_db::LensDbAutoMatchOutcomeV1,
    ) -> anyhow::Result<()> {
        if !self
            .lens_groups
            .iter()
            .any(|group| group.id == lens_group_id)
        {
            anyhow::bail!("lens group not found: {lens_group_id}");
        }
        let decision = match outcome {
            crate::lens_db::LensDbAutoMatchOutcomeV1::Matched(_) => {
                anyhow::bail!(
                    "use apply_lens_db_match_to_group() to persist an accepted lens DB match"
                )
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::Ambiguous(ambiguous) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(crate::lens_db::LensDbNoMatchV1 {
                    query: ambiguous.query.clone(),
                    reason: crate::lens_db::LensDbNoMatchReasonV1::Ambiguous,
                    guidance: ambiguous.guidance.clone(),
                })
            }
            crate::lens_db::LensDbAutoMatchOutcomeV1::NoMatch(no_match) => {
                crate::lens_db::LensDbProjectDecisionV1::NoMatch(no_match.clone())
            }
        };
        self.lens_db_decisions
            .insert(lens_group_id.to_string(), decision);
        Ok(())
    }

    pub fn clear_lens_db_decision(&mut self, lens_group_id: &str) -> bool {
        self.lens_db_decisions.remove(lens_group_id).is_some()
    }
}

fn lens_db_query_specificity(query: &crate::lens_db::LensDbMatchQueryV1) -> (u8, u8, u8, u8, u8) {
    (
        query.lens_model.is_some() as u8,
        query.camera_model.is_some() as u8,
        query.camera_make.is_some() as u8,
        query.focal_length_mm.is_some() as u8,
        query.orientation.is_some() as u8,
    )
}

#[cfg(test)]
mod tests;
