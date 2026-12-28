//! Project files: the versioned schema, its settings, loading, saving and
//! validation, and the lens and camera databases used with it.

pub mod adapters;
pub mod annotations;
pub mod append;
pub mod camera_db;
mod camera_solution;
mod control_point_assistant;
mod editor_ui;
pub mod external_tools;
pub mod factory_db;
pub mod global_db;
mod hashing;
pub mod hooks;
pub mod index_remap;
mod io;
mod lens_binding;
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
mod response_curve;
pub mod review;
mod rig;
pub mod samples;
mod seam_constraints;
mod sequence;
mod stereo;
mod template;
mod validation;

pub use recipes::RecipeV1;
pub use samples::{fixture_project, SampleProjectKind, WrittenSampleProject};

pub use camera_db::{
    load_or_create_global_camera_sensor_db, resolve_project_camera_metadata, seed_camera_sensor_db,
    CameraIdentityAliasV1, CameraMetadataOverrideV1, CameraSensorDbEntryV1, CameraSensorDbV1,
};
pub use camera_solution::{
    build_camera_solution, build_camera_solution_with_placement,
    camera_solution_covers_exactly_the_included, camera_solution_inputs_hash,
    camera_solution_is_current,
};
pub use control_point_assistant::{ControlPointAssistantSettingsV1, ExclusionRectV1};
pub use editor_ui::{
    DetailViewerModeV1, DetailViewerStateV1, EditorOverlayPrefsV1, EditorPostProcessStateV1,
    EditorPreviewModeV1, EditorUiStateV1,
};
pub use global_db::{default_camera_sensor_db_path, default_lens_db_path, default_user_config_dir};
pub use hashing::{
    compute_image_hash_first_1mb, compute_image_hash_full, compute_image_hash_v2,
    compute_mask_hash, file_stamp, image_mtime_key, is_known_image_hash_algorithm,
    record_image_hash_v2, refresh_image_hash_identities, write_mask_asset_png,
    ImageHashRefreshSummaryV1, HASH_ALGORITHM_FULL_V2, HASH_ALGORITHM_PREFIX_1MB_V1,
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
pub use project::{ImageRef, MaskRefV1, PanobellaProjectV1, ProjectImageV1, UnplacedReasonV1};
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

fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests;
