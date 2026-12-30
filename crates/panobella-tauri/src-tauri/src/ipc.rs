//! IPC command classification.
//!
//! Every command registered in `app_runtime.rs::run`'s `generate_handler!` must
//! appear in exactly one of:
//! - [`POLICIES`] — the command is security-relevant and must call
//!   [`authorize`] at the start of its body with the matching capability.
//! - [`SAFE_NO_POLICY_COMMANDS`] — the command is genuinely low-risk
//!   (pure read, or in-memory state mutation that is fully recoverable via
//!   undo/autosave and does not touch the filesystem or launch processes).
//!
//! The `every_ipc_command_is_classified` test enforces this invariant so that
//! adding a new command without classifying it fails CI.
//!
//! ## Grant enforcement
//!
//! The high-impact grant checks consult the process-global [`WindowGrants`]
//! singleton, which keeps one grant set **per window** (`WindowGrants.by_window`;
//! see `DEFAULT_WINDOW_LABEL` for how legacy callers map to the main window).
//! At startup the main window is populated with [`BASELINE_GRANTED_CAPABILITIES`]
//! and non-main windows restore their persisted sets from settings.json, so
//! existing app behavior is preserved. Grants are surfaced to the user via the
//! `grants_list` / `grants_grant` / `grants_revoke` IPC commands (gated by
//! [`CommandCapability::AppAdmin`]); cross-window or cross-origin isolation
//! beyond this per-window split is a future revision, localized to
//! [`GrantStore`]/[`authorize_in_window`].

use serde::Serialize;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandRisk {
    ReadOnly,
    ProjectMutation,
    FilesystemMutation,
    ProcessLaunch,
    ExternalAutomation,
}

impl CommandRisk {
    /// Whether commands at this risk level require an explicit grant in the
    /// [`GrantStore`] in addition to the capability-tag check. Lower-impact
    /// risks (read-only queries, in-memory project mutations recoverable via
    /// undo) do not require a grant so that day-to-day editing remains
    /// friction-free.
    pub fn requires_explicit_grant(self) -> bool {
        matches!(
            self,
            CommandRisk::ProcessLaunch
                | CommandRisk::ExternalAutomation
                | CommandRisk::FilesystemMutation
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandCapability {
    AppRead,
    AppAdmin,
    ProjectEdit,
    CacheAdmin,
    ExternalTools,
    Hooks,
    MetadataWrite,
    ExportCreate,
    FilesystemExport,
    FileDialog,
    OpenExternal,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct CommandPolicy {
    pub command: &'static str,
    pub capability: CommandCapability,
    pub risk: CommandRisk,
    pub requires_user_path: bool,
}

/// Security-relevant commands. Each entry MUST have a matching
/// `ipc::authorize(<command name>, ipc::CommandCapability::X)?;` call as the
/// first statement of the corresponding `#[tauri::command(rename_all = "snake_case")]` body in
/// `main.rs`. The `every_ipc_command_is_classified` test catches orphans.
pub const POLICIES: &[CommandPolicy] = &[
    // ---- Cache administration ----
    CommandPolicy {
        command: "cache_prune",
        capability: CommandCapability::CacheAdmin,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "cache_repair",
        capability: CommandCapability::CacheAdmin,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "cache_check",
        capability: CommandCapability::CacheAdmin,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    // ---- App / settings / session ----
    CommandPolicy {
        command: "app_quit_confirmed",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "app_mark_recent_file",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "app_open_path_in_new_window",
        capability: CommandCapability::OpenExternal,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "app_register_session_target",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "app_unregister_session_target",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "settings_set_preferences",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "settings_set_restore_last_session",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "grants_grant",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "grants_revoke",
        capability: CommandCapability::AppAdmin,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // ---- External tools / roundtrip ----
    CommandPolicy {
        command: "adapters_save_user_config",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    // Runs the version query of every configured adapter tool.
    CommandPolicy {
        command: "plugins_inventory",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "external_tools_save_config",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "external_tools_open_path",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "job_start_external_tools_handoff",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ExternalAutomation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "roundtrip_reimport_handoff",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "roundtrip_reimport_layers",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "roundtrip_layers_bridge_photoshop",
        capability: CommandCapability::ExternalTools,
        risk: CommandRisk::ExternalAutomation,
        requires_user_path: true,
    },
    // ---- Hooks ----
    CommandPolicy {
        command: "hooks_validate_config",
        capability: CommandCapability::Hooks,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "hooks_preview_test",
        capability: CommandCapability::Hooks,
        risk: CommandRisk::ExternalAutomation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "job_start_hooks_test",
        capability: CommandCapability::Hooks,
        risk: CommandRisk::ExternalAutomation,
        requires_user_path: false,
    },
    // ---- Metadata repair ----
    CommandPolicy {
        command: "metadata_fix_preview",
        capability: CommandCapability::MetadataWrite,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "metadata_fix_apply",
        capability: CommandCapability::MetadataWrite,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // ---- Project lifecycle (file-backed or destructive) ----
    CommandPolicy {
        command: "project_open",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_new",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "tutorial_start_tiny",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_save",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // "Send Temporary Copy to Batch Stitcher": snapshots the session
    // project into the config dir without touching the session project path.
    CommandPolicy {
        command: "project_save_temporary_copy",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    // Audit follow-up 2026-11-11: reference-aware cleanup of the
    // temporary-copies directory (only app-created `*-send-*.project.json`
    // snapshots are eligible; queue files and rendered outputs are
    // retained — see `panobella_batch::temp_copy_reclaim`).
    CommandPolicy {
        command: "temporary_copies_cleanup",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_fetch_sample_photos",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_add_images",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_append_project",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_align_to_reference",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_remove_images",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_import_rig",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_export_rig",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_apply_builtin_recipe",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_apply_recipe_file",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_restore_autosave",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_restore_recovery_point_to_disk",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    // ---- Project destructive sub-structures ----
    CommandPolicy {
        command: "project_clear_straighten_constraints",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_clear_cp_exclusion_rects",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_remove_cp_exclusion_rect",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_remove_patch",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_patch_draw_brush",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_draw_brush",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_draw_brush_stroke",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_clear",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_invert_exclude",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // Mask panel: fill/copy/paste share the brush
    // commands' project-mutation classification; the PNG import/export pair
    // carries the user-picked-path intake (import also mutates the project).
    CommandPolicy {
        command: "mask_fill",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_copy",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_paste",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_load_png",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "mask_save_png",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "mask_suggest_apply",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_suggest_apply_lens_group",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "mask_suggest_apply_all",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // ---- Seam constraints (ADR-0032) ----
    CommandPolicy {
        command: "seam_constraint_apply_stroke",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "seam_constraint_clear",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // ---- Lens profile / lens db (persistent) ----
    CommandPolicy {
        command: "project_lens_profile_import_opencv",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_lens_profile_import_panobella_exchange",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_lens_profile_export_panobella_exchange",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_lens_profile_export_opencv",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_lens_db_auto_match",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_apply_resolved_match",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_group_set_model",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_record_outcome",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_clear_decision",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_prepare_save",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_commit_save",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_lens_db_restore_backup",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    // ---- Lens Database dialog ----
    // `lens_db_list` is a pure read of the app-config store and lives in
    // SAFE_NO_POLICY_COMMANDS (same classification as `external_tools_get_config`).
    CommandPolicy {
        command: "lens_db_add_entry",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "lens_db_delete",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    // ---- Camera Database dialog ----
    // `camera_db_list` is a pure read of the app-config store — same
    // classification as `lens_db_list` (SAFE_NO_POLICY_COMMANDS).
    CommandPolicy {
        command: "camera_db_add",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "camera_db_remove",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "calibration_solve_lens_group",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "calibration_save_profile",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_store_response_curve_asset",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "recipe_export_builtin",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "editor_reframe",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // ---- Jobs / batch ----
    CommandPolicy {
        command: "job_start_align",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "job_start_closer_search",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    // Optimizer panel / Project ▸ Optimize: re-solves the session
    // project from stored control points and persists the solution (the
    // align job's solve+persist stage).
    CommandPolicy {
        command: "optimizer_run",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "job_start_create",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_export_ptgui",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_save_as_template",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "project_reset_alignment",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "project_reload_images",
        capability: CommandCapability::ProjectEdit,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "crash_reports_recent",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "crash_report_read",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "job_start_snapshot",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "job_start_export_bottom_face",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // Detail Viewer "Save snapshot…": writes the user-picked PNG path (the
    // only security-relevant part; the render itself is read-only).
    CommandPolicy {
        command: "detail_view_save_snapshot",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "job_cancel",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "open_gpu_preview",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "batch_list_create",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // "Save and send to Batch Stitcher": appends the current session
    // project as one pending job (creates the list when missing).
    CommandPolicy {
        command: "batch_list_add_project_job",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_list_combine",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_builder_create_batch_list",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_builder_manifest_read",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_builder_manifest_write",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // Batch Builder wizard "Generate projects": writes per-group
    // projects plus the batch list (same mutation class as the expert
    // builder's create command).
    CommandPolicy {
        command: "batch_builder_generate_projects",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_queue_start",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_queue_pause",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_queue_resume",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_queue_cancel",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_job_retry",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "batch_job_cancel",
        capability: CommandCapability::ExportCreate,
        risk: CommandRisk::ProjectMutation,
        requires_user_path: true,
    },
    // ---- Filesystem read of user-picked paths ----
    CommandPolicy {
        command: "image_dimensions",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "image_embedded_metadata_summary",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "plugins_export_inventory_snapshot",
        capability: CommandCapability::FilesystemExport,
        risk: CommandRisk::FilesystemMutation,
        requires_user_path: true,
    },
    // ---- OS integration ----
    CommandPolicy {
        command: "dialog_open_files",
        capability: CommandCapability::FileDialog,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "dialog_open_folder",
        capability: CommandCapability::FileDialog,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "dialog_save_file",
        capability: CommandCapability::FileDialog,
        risk: CommandRisk::ReadOnly,
        requires_user_path: false,
    },
    CommandPolicy {
        command: "read_text_file",
        capability: CommandCapability::AppRead,
        risk: CommandRisk::ReadOnly,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "open_path",
        capability: CommandCapability::OpenExternal,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "open_containing_folder",
        capability: CommandCapability::OpenExternal,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: true,
    },
    CommandPolicy {
        command: "open_external",
        capability: CommandCapability::OpenExternal,
        risk: CommandRisk::ProcessLaunch,
        requires_user_path: false,
    },
];

/// Commands that are pure read or fully-recoverable in-memory state mutations.
/// They are explicitly enumerated (not implicitly "anything not in POLICIES")
/// so that adding a new command without classifying it breaks the
/// `every_ipc_command_is_classified` test.
///
/// Membership criteria:
/// - Returns data without side effects (read), OR
/// - Mutates only in-memory project/editor state that is recoverable via
///   `project_undo`/autosave and does not touch the filesystem, launch
///   processes, or invoke external automation.
pub const SAFE_NO_POLICY_COMMANDS: &[&str] = &[
    "app_get_launch_context",
    "app_take_opened_file",
    "app_get_recent_files",
    "app_plan_open_paths",
    "batch_list_get",
    "batch_lock_info",
    "batch_queue_status",
    "batch_job_read_log",
    "batch_job_read_report_json",
    "batch_job_read_run_report_json",
    "batch_builder_plan",
    // wizard detect: pure read (folder scan + in-memory grouping).
    "batch_builder_detect_groups",
    "stitch_preview",
    "load_image_preview",
    "load_image_preview_by_id",
    "image_render_warped_thumb",
    "settings_get",
    "settings_list_gpu_devices",
    "settings_get_gpu_render_diagnostics",
    "settings_get_monitor_preview_status",
    "hooks_status",
    "adapters_status",
    "external_tools_get_config",
    "cache_stats",
    "project_get",
    "project_get_source_pixel",
    "project_detail_to_base_coord",
    "project_get_wdir_at_uv",
    "project_wdir_to_yaw_pitch",
    "project_set_image_enabled",
    "project_set_image_viewpoint_correction",
    "project_set_images_viewpoint_correction",
    "project_set_images_enabled",
    "project_set_image_groups",
    "project_reorder_images",
    "project_set_image_wb_offsets",
    "project_set_image_pose",
    "grid_inspect",
    "project_snap_poses_to_grid",
    "project_set_image_photometric",
    "project_set_image_camera_override",
    "project_set_lens_group_camera_override",
    "project_reapply_camera_metadata",
    "project_set_metadata_placement_project_enabled",
    "project_set_metadata_placement_auto_level",
    "project_set_metadata_placement_level_from_lines",
    "project_set_metadata_placement_already_positioned_mode",
    "project_set_metadata_placement_image_enabled",
    "project_auto_detect_brackets",
    "project_set_stitch_mode",
    "project_set_planar_settings",
    "project_add_straighten_constraint",
    "project_set_photometric",
    "project_set_color_management",
    "project_set_optimize",
    "project_set_control_point_assistant",
    "project_set_cp_exclusion_rects",
    "project_set_parallax",
    "project_set_rig",
    "project_set_stereo",
    "lens_profiles_get_status",
    "lens_db_list",
    "camera_db_list",
    "metadata_set_output",
    "editor_set_output_size",
    "project_lens_profile_create_from_lens_group",
    "project_lens_profile_add",
    "project_lens_profile_apply_to_lens_group",
    "project_lens_profile_apply_to_lens_groups",
    "project_lens_profile_reapply_bindings",
    "project_lens_profile_rename",
    "project_lens_profile_remove",
    "recipes_list_builtin",
    "project_add_patch",
    "project_update_patch",
    "project_reorder_patches",
    "project_set_annotations",
    "project_patch_get_mask_preview",
    "vignetting_get_preview",
    "project_list_recovery_points",
    "project_undo",
    "project_redo",
    "project_add_nadir_patch",
    "editor_set_projection",
    "editor_set_rotation",
    "editor_set_view_offset",
    "editor_reset_view",
    "editor_set_rectilinear_hfov",
    "editor_set_projection_compression",
    "editor_set_crop_rect",
    "editor_reset_crop",
    "editor_auto_crop",
    "editor_auto_center",
    "planar_fit_canvas_to_bounds",
    "editor_set_overlays",
    "editor_set_detail_viewer",
    "editor_set_post_process_preview_mode",
    "project_estimate_response_curve",
    "project_set_image_response_curve",
    "project_set_lens_group_response_curve",
    "project_set_output_color_profiles",
    "project_set_output_blend_planes",
    "project_set_output_hdr_blend_planes",
    "project_set_photometric_hdr_merge_using",
    "cp_assistant_analyze",
    "cp_assistant_regenerate",
    "cp_list",
    "cp_add",
    "cp_delete",
    "cp_delete_many",
    "cp_delete_all",
    "cp_delete_worst",
    "cp_cleanup_non_adjacent",
    "editor_render_preview",
    "editor_get_render_extras",
    "detail_view_render",
    "sample_pixel_color",
    "project_apply_white_balance_dropper",
    "project_apply_hdr_exposure_dropper",
    "mask_get_overlay",
    "seam_constraint_get_overlay",
    "seam_spot_candidates",
    "project_defaults",
    "mask_suggest_semantic_plugin_ids",
    "mask_suggest_deghost_exclude_get_overlay",
    "mask_suggest_semantic_get_overlay",
    "help_get_page",
    "help_get_asset_base64",
    "jobs_list",
    "job_get",
    "grants_list",
    "ipc_command_policy",
];

pub fn policy_for(command: &str) -> Option<&'static CommandPolicy> {
    POLICIES.iter().find(|policy| policy.command == command)
}

#[cfg(test)]
pub fn sensitive_commands() -> impl Iterator<Item = &'static str> {
    POLICIES.iter().map(|policy| policy.command)
}

/// Capabilities pre-granted at startup so existing app behavior is preserved
/// when grant enforcement is enabled. A future UI revision will surface
/// grant/revoke to the end user; until then, this baseline keeps the app
/// usable while still exercising the enforcement path for tests and for any
/// future capability that opts out of the baseline.
pub const BASELINE_GRANTED_CAPABILITIES: &[CommandCapability] = &[
    CommandCapability::AppAdmin,
    CommandCapability::ProjectEdit,
    CommandCapability::CacheAdmin,
    CommandCapability::ExternalTools,
    CommandCapability::Hooks,
    CommandCapability::MetadataWrite,
    CommandCapability::ExportCreate,
    CommandCapability::FilesystemExport,
    CommandCapability::OpenExternal,
    // FileDialog and AppRead are intentionally not in the baseline because
    // their policy risks (ReadOnly) do not require explicit grants — see
    // CommandRisk::requires_explicit_grant.
];

/// Process-global store of currently-granted capabilities. Consulted by
/// [`authorize`] for capabilities whose policy risk requires an explicit
/// grant. Modifications via [`GrantStore::grant`] / [`GrantStore::revoke`]
/// take effect immediately for subsequent `authorize` calls.
#[derive(Debug, Default)]
pub struct GrantStore {
    granted: Mutex<HashSet<CommandCapability>>,
}

impl GrantStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build a store pre-populated with [`BASELINE_GRANTED_CAPABILITIES`].
    pub fn with_baseline_grants() -> Self {
        let store = Self::new();
        for cap in BASELINE_GRANTED_CAPABILITIES {
            store.grant(*cap);
        }
        store
    }

    pub fn grant(&self, capability: CommandCapability) {
        if let Ok(mut set) = self.granted.lock() {
            set.insert(capability);
        }
    }

    pub fn revoke(&self, capability: CommandCapability) {
        if let Ok(mut set) = self.granted.lock() {
            set.remove(&capability);
        }
    }

    pub fn is_granted(&self, capability: CommandCapability) -> bool {
        self.granted
            .lock()
            .map(|set| set.contains(&capability))
            .unwrap_or(false)
    }

    pub fn list(&self) -> Vec<CommandCapability> {
        self.granted
            .lock()
            .map(|set| {
                let mut v: Vec<_> = set.iter().copied().collect();
                v.sort_by_key(|c| *c as u8);
                v
            })
            .unwrap_or_default()
    }
}

/// Default window label used by [`authorize`] when no window context is
/// supplied. The Tauri main window is labeled `"main"` by `tauri.conf.json`,
/// so legacy callers (which don't pass a window label) implicitly authorize
/// against the main window's grants.
pub const DEFAULT_WINDOW_LABEL: &str = "main";

/// Per-window grant isolation. Each window has its own [`GrantStore`]; the
/// main window ([`DEFAULT_WINDOW_LABEL`]) is initialized with
/// [`BASELINE_GRANTED_CAPABILITIES`] so existing app functionality works.
/// Other windows (e.g., spawned preview windows) start empty and are
/// fail-closed until explicitly granted.
///
/// Use [`WindowGrants::authorize`] (or the free function
/// [`authorize_in_window`]) to check grants for a specific window. Use
/// [`authorize`] (no window param) for legacy callers that implicitly target
/// the main window.
#[derive(Debug, Default)]
pub struct WindowGrants {
    by_window: Mutex<std::collections::HashMap<String, GrantStore>>,
}

impl WindowGrants {
    pub fn new() -> Self {
        Self::default()
    }

    /// Initialize with the main window pre-granted the baseline set.
    pub fn with_main_baseline() -> Self {
        let me = Self::new();
        me.ensure_main_baseline();
        me
    }

    /// Idempotently populate the main window with baseline grants. Called at
    /// startup; safe to call repeatedly.
    pub fn ensure_main_baseline(&self) {
        if let Ok(mut map) = self.by_window.lock() {
            map.entry(DEFAULT_WINDOW_LABEL.to_string())
                .or_insert_with(GrantStore::with_baseline_grants);
        }
    }

    /// Returns true if `capability` is granted in `window_label`. Windows
    /// without an explicit entry are fail-closed (return false), except the
    /// main window which is auto-populated with the baseline on first access
    /// via [`Self::ensure_main_baseline`].
    pub fn is_granted(&self, window_label: &str, capability: CommandCapability) -> bool {
        let Ok(map) = self.by_window.lock() else {
            return false;
        };
        match map.get(window_label) {
            Some(store) => store.is_granted(capability),
            None => false,
        }
    }

    pub fn grant(&self, window_label: &str, capability: CommandCapability) {
        if let Ok(mut map) = self.by_window.lock() {
            map.entry(window_label.to_string())
                .or_insert_with(GrantStore::new)
                .grant(capability);
        }
    }

    pub fn revoke(&self, window_label: &str, capability: CommandCapability) {
        if let Ok(map) = self.by_window.lock() {
            if let Some(store) = map.get(window_label) {
                store.revoke(capability);
            }
        }
    }

    pub fn list_for_window(&self, window_label: &str) -> Vec<CommandCapability> {
        let Ok(map) = self.by_window.lock() else {
            return Vec::new();
        };
        match map.get(window_label) {
            Some(store) => store.list(),
            None => Vec::new(),
        }
    }

    /// Test-only: enumerate all known window labels.
    #[cfg(test)]
    pub fn window_labels(&self) -> Vec<String> {
        let Ok(map) = self.by_window.lock() else {
            return Vec::new();
        };
        let mut v: Vec<_> = map.keys().cloned().collect();
        v.sort();
        v
    }

    /// Snapshot every window's grant set as `(window_label, [capabilities])`
    /// tuples in stable order. Used by the grants inspection IPC
    /// (`commands/grants.rs`) and by persistence round-trip tests.
    pub fn snapshot(&self) -> Vec<(String, Vec<CommandCapability>)> {
        let Ok(map) = self.by_window.lock() else {
            return Vec::new();
        };
        let mut out: Vec<_> = map
            .iter()
            .map(|(label, store)| (label.clone(), store.list()))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Apply a snapshot previously produced by [`Self::snapshot`]. Merges
    /// into the current state (does not clear windows not present in the
    /// snapshot, to avoid wiping live state during a settings reload). Wired
    /// at startup from persisted settings (`app_runtime::run`).
    pub fn apply_snapshot(&self, snapshot: &[(String, Vec<CommandCapability>)]) {
        for (label, caps) in snapshot {
            // Don't touch the main window's baseline via snapshot apply —
            // its grants come from BASELINE_GRANTED_CAPABILITIES at startup
            // and live user actions, not from persistence. Persisted grants
            // for non-main windows are loaded as-is.
            if label == DEFAULT_WINDOW_LABEL {
                continue;
            }
            for cap in caps {
                self.grant(label, *cap);
            }
        }
    }
}

pub fn global_grants() -> &'static WindowGrants {
    static STORE: OnceLock<WindowGrants> = OnceLock::new();
    STORE.get_or_init(WindowGrants::with_main_baseline)
}

/// Public accessor for IPC commands (`grants_*`) that need to read/mutate
/// the global window-grants state.
pub fn global_window_grants() -> &'static WindowGrants {
    global_grants()
}

/// Reset the main window's grant store to the baseline set, and drop all
/// non-main windows. Test-only helper; not available in release builds
/// because grant enforcement is stateful and tests need a known start state.
#[cfg(test)]
pub fn reset_global_grants_to_baseline() {
    let grants = global_grants();
    if let Ok(mut map) = grants.by_window.lock() {
        map.clear();
        map.insert(
            DEFAULT_WINDOW_LABEL.to_string(),
            GrantStore::with_baseline_grants(),
        );
    }
}

/// Test-only accessor for the global window-grants state.
#[cfg(test)]
pub fn global_grants_for_test() -> &'static WindowGrants {
    global_grants()
}

/// Authorize `command` for the main window. Legacy callers that don't have
/// window context implicitly authorize against [`DEFAULT_WINDOW_LABEL`].
/// Prefer [`authorize_in_window`] for commands that have a `tauri::Window`
/// parameter, so per-window isolation actually takes effect.
#[allow(dead_code)]
pub fn authorize(command: &str, required: CommandCapability) -> Result<(), String> {
    authorize_in_window(command, required, DEFAULT_WINDOW_LABEL)
}

/// Authorize `command` for a specific window. See [`WindowGrants`] for the
/// per-window model and [`authorize`] for the legacy main-window shorthand.
pub fn authorize_in_window(
    command: &str,
    required: CommandCapability,
    window_label: &str,
) -> Result<(), String> {
    let policy = policy_for(command).ok_or_else(|| format!("missing IPC policy for {command}"))?;
    if policy.capability != required {
        return Err(format!(
            "IPC policy mismatch for {command}: expected {:?}, got {:?}",
            required, policy.capability
        ));
    }
    if policy.risk.requires_explicit_grant() && !global_grants().is_granted(window_label, required)
    {
        return Err(format!(
            "IPC capability {:?} (required by {command} at risk {:?}) is not granted in window '{window_label}'; \
             use grants_grant to elevate",
            required, policy.risk
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every command classified as "safe" must not also have a policy.
    /// Every policy command must not also be in the safe list.
    #[test]
    fn policies_and_safe_list_are_disjoint() {
        for policy in POLICIES {
            assert!(
                !SAFE_NO_POLICY_COMMANDS.contains(&policy.command),
                "command {} appears in both POLICIES and SAFE_NO_POLICY_COMMANDS",
                policy.command
            );
        }
    }

    /// Policy entries should be unique.
    #[test]
    fn policy_commands_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for policy in POLICIES {
            assert!(
                seen.insert(policy.command),
                "duplicate policy entry for {}",
                policy.command
            );
        }
    }

    /// Safe-list entries should be unique.
    #[test]
    fn safe_commands_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for command in SAFE_NO_POLICY_COMMANDS {
            assert!(
                seen.insert(*command),
                "duplicate safe-list entry for {}",
                command
            );
        }
    }

    // ---- Source-tree walking ----
    //
    // The classification tests intentionally do NOT depend on any single file
    // layout: commands, the `generate_handler!` registry, and `ipc::authorize`
    // call sites may each live in any module under `src-tauri/src/` (the
    // module split relies on this). The walkers below scan every `.rs`
    // file in the tree, with `#[cfg(test)]` module blocks removed so test-only
    // code never pollutes the results.

    /// Recursively collect every `.rs` file under `src-tauri/src/`, sorted for
    /// deterministic iteration.
    fn collect_shell_rs_sources() -> Vec<std::path::PathBuf> {
        fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    collect(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }
        let src_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut out = Vec::new();
        collect(&src_dir, &mut out);
        out.sort();
        assert!(
            out.len() >= 5,
            "expected to find the shell source files under {}, found {}",
            src_dir.display(),
            out.len()
        );
        out
    }

    /// Read each shell source file and strip its `#[cfg(test)]` module blocks,
    /// returning `(display_path, stripped_text)` pairs in deterministic order.
    fn collect_shell_source_text() -> Vec<(String, String)> {
        collect_shell_rs_sources()
            .into_iter()
            .map(|path| {
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
                let display = path
                    .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                (display, strip_cfg_test_modules(&text))
            })
            .collect()
    }

    /// Index of the `}` matching the `{` at `body[0]`, or None. A
    /// literal-aware depth counter: skips line/block comments and string/char
    /// literals so braces inside them (e.g. `b'{'`, format strings) do not
    /// throw off the count. Still not a full parser (raw strings are not
    /// handled), but robust for the code in this crate.
    fn find_matching_brace(body: &str) -> Option<usize> {
        let bytes = body.as_bytes();
        let mut i = 0usize;
        let mut depth = 0i64;
        while i < bytes.len() {
            let b = bytes[i];
            match b {
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                }
                b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                    i += 2;
                    let mut nested = 1i64;
                    while i < bytes.len() && nested > 0 {
                        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                            nested += 1;
                            i += 2;
                        } else if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                            nested -= 1;
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                b'"' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i += 2;
                        } else if bytes[i] == b'"' {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                }
                b'\'' => {
                    // Char literal ('x' or '\x' with escapes, including
                    // multi-byte escapes like '\u{{...}}') vs a lifetime
                    // ('static): only the literal forms consume input.
                    if i + 2 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 3;
                        while i < bytes.len() && bytes[i] != b'\'' {
                            i += 1;
                        }
                        i += 1;
                    } else if i + 2 < bytes.len() && bytes[i + 2] == b'\'' {
                        i += 3;
                    } else {
                        i += 1;
                    }
                }
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                    i += 1;
                }
                _ => i += 1,
            }
        }
        None
    }

    /// Remove every `#[cfg(test)] mod NAME { ... }` block so test-only
    /// declarations never enter the scans. Other `#[cfg(test)]` items (e.g. a
    /// single test helper fn) are left alone: they cannot contain
    /// `#[tauri::command(rename_all = "snake_case")]` definitions or `ipc::authorize` call sites.
    fn strip_cfg_test_modules(src: &str) -> String {
        const ATTR: &str = "#[cfg(test)]";
        let mut out = String::with_capacity(src.len());
        let mut rest = src;
        while let Some(idx) = rest.find(ATTR) {
            let after_attr = &rest[idx + ATTR.len()..];
            // The attribute must start its own line. Mentions inside doc
            // comments or mid-line discussion never begin a line bare.
            let at_line_start = rest[..idx]
                .rfind('\n')
                .map_or(idx == 0, |nl| rest[nl + 1..idx].trim().is_empty());
            let trimmed = after_attr.trim_start();
            let is_mod =
                trimmed.starts_with("mod") && trimmed[3..].starts_with(|c: char| c.is_whitespace());
            if !at_line_start || !is_mod {
                // Keep non-module (or non-declaration) occurrences untouched.
                out.push_str(&rest[..idx + ATTR.len()]);
                rest = after_attr;
                continue;
            }
            out.push_str(&rest[..idx]);
            let Some(open_rel) = trimmed.find('{') else {
                // `#[cfg(test)] mod name;` (out-of-line module): drop the decl.
                rest = trimmed;
                continue;
            };
            let body = &trimmed[open_rel..];
            let Some(close_rel) = find_matching_brace(body) else {
                // Unbalanced (should not happen); keep scanning past the attr.
                rest = after_attr;
                continue;
            };
            rest = &body[close_rel + 1..];
        }
        out.push_str(rest);
        out
    }

    /// Find `fn NAME` declarations carrying a `#[tauri::command(rename_all = "snake_case")]` attribute in
    /// already-stripped shell source. The attribute must be the whole line so
    /// doc comments mentioning it (e.g. in ipc.rs) do not match.
    fn parse_tauri_command_fn_names(stripped: &str) -> Vec<String> {
        let mut names = Vec::new();
        let mut lines = stripped.lines();
        while let Some(line) = lines.next() {
            if line.trim() != "#[tauri::command(rename_all = \"snake_case\")]" {
                continue;
            }
            // The declaration may be preceded by further attributes; skip
            // blank lines and attributes until the fn line is reached.
            for next in lines.by_ref() {
                let trimmed = next.trim();
                if trimmed.is_empty() || trimmed.starts_with("#[") {
                    continue;
                }
                let decl = trimmed
                    .strip_prefix("pub(crate) ")
                    .or_else(|| trimmed.strip_prefix("pub "))
                    .unwrap_or(trimmed);
                let decl = decl.strip_prefix("async ").unwrap_or(decl);
                if let Some(rest) = decl.strip_prefix("fn ") {
                    let name: String = rest
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        names.push(name);
                    }
                }
                break;
            }
        }
        names
    }

    /// Parse `crate::NAME,` entries out of every `generate_handler!` block in
    /// the shell source tree (whatever file it lives in). This is
    /// intentionally a small line-oriented scan rather than a Rust parser —
    /// the block format is stable and hand-maintained.
    fn parse_generate_handler_command_names() -> Vec<String> {
        let mut names = Vec::new();
        for (_path, text) in collect_shell_source_text() {
            let mut in_handler = false;
            for line in text.lines() {
                let trimmed = line.trim();
                if !in_handler {
                    if trimmed.contains("generate_handler!") {
                        in_handler = true;
                    }
                    continue;
                }
                // End of the macro invocation.
                if trimmed.starts_with("])") || trimmed == "]" {
                    break;
                }
                if let Some(rest) = trimmed.strip_prefix("crate::") {
                    let path = rest.trim_end_matches(',');
                    // Registry entries may live in nested command modules
                    // (e.g. `crate::commands::batch::batch_list_get`);
                    // the command identity is the final path segment.
                    let name = path.rsplit("::").next().unwrap_or(path);
                    if !name.is_empty()
                        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
                    {
                        names.push(name.to_string());
                    }
                }
            }
        }
        names
    }

    /// Every `#[tauri::command(rename_all = "snake_case")]` function anywhere in the shell source tree
    /// must be classified as either security-relevant (in POLICIES) or
    /// explicitly safe (in SAFE_NO_POLICY_COMMANDS). This is the walker that
    /// guards the module split: an unclassified command in ANY module
    /// (not just the file that registers it) fails the suite.
    #[test]
    fn every_tauri_command_attribute_is_classified() {
        let sources = collect_shell_source_text();
        let policy_names: std::collections::HashSet<&str> =
            POLICIES.iter().map(|p| p.command).collect();

        let mut found = 0usize;
        let mut unclassified = Vec::new();
        let mut both = Vec::new();
        for (path, text) in &sources {
            for name in parse_tauri_command_fn_names(text) {
                found += 1;
                let in_policies = policy_names.contains(name.as_str());
                let in_safe = SAFE_NO_POLICY_COMMANDS.contains(&name.as_str());
                match (in_policies, in_safe) {
                    (false, false) => unclassified.push(format!("{path}: {name}")),
                    (true, true) => both.push(format!("{path}: {name}")),
                    _ => {}
                }
            }
        }
        assert!(
            found >= 50,
            "attribute walker found only {found} #[tauri::command(rename_all = \"snake_case\")] fns; \
             the scanner is probably broken (expected the full ~190-command surface)"
        );
        assert!(
            unclassified.is_empty(),
            "#[tauri::command(rename_all = \"snake_case\")] fns missing from both POLICIES and SAFE_NO_POLICY_COMMANDS \
             (classify each one): {unclassified:?}"
        );
        assert!(
            both.is_empty(),
            "#[tauri::command(rename_all = \"snake_case\")] fns classified as both policy-governed and safe (pick one): {both:?}"
        );
    }

    /// Every command registered in `generate_handler!` must be classified as
    /// either security-relevant (in POLICIES, with a matching authorize()
    /// call) or explicitly safe (in SAFE_NO_POLICY_COMMANDS). Adding a new
    /// command without classifying it breaks this test.
    #[test]
    fn every_ipc_command_is_classified() {
        let handler_names = parse_generate_handler_command_names();
        assert!(
            !handler_names.is_empty(),
            "failed to parse any command names from generate_handler! in the shell source tree"
        );

        let policy_names: std::collections::HashSet<&str> =
            POLICIES.iter().map(|p| p.command).collect();

        let mut unclassified = Vec::new();
        let mut both = Vec::new();
        for name in &handler_names {
            let in_policies = policy_names.contains(name.as_str());
            let in_safe = SAFE_NO_POLICY_COMMANDS.contains(&name.as_str());
            match (in_policies, in_safe) {
                (false, false) => unclassified.push(name.clone()),
                (true, true) => both.push(name.clone()),
                _ => {}
            }
        }
        assert!(
            unclassified.is_empty(),
            "commands registered in generate_handler! but missing from both POLICIES and \
             SAFE_NO_POLICY_COMMANDS (classify each one): {unclassified:?}"
        );
        assert!(
            both.is_empty(),
            "commands classified as both policy-governed and safe (pick one): {both:?}"
        );
    }

    /// Catch stale entries: a policy or safe-list entry that no longer
    /// corresponds to a registered command should be removed.
    #[test]
    fn no_orphan_classifications() {
        let handler_names = parse_generate_handler_command_names();
        let registered: std::collections::HashSet<&str> =
            handler_names.iter().map(|s| s.as_str()).collect();

        for policy in POLICIES {
            assert!(
                registered.contains(policy.command),
                "POLICIES references '{}' but it is not in generate_handler!",
                policy.command
            );
        }
        for command in SAFE_NO_POLICY_COMMANDS {
            assert!(
                registered.contains(command),
                "SAFE_NO_POLICY_COMMANDS references '{}' but it is not in generate_handler!",
                command
            );
        }
    }

    /// Walk the whole shell source tree (with `#[cfg(test)]` modules stripped
    /// in every file, so negative tests like
    /// `ipc::authorize("missing_command", ...).is_err()` never pollute the
    /// results) and find every `ipc::authorize(` call site, returning the
    /// command-name string literal that appears immediately after the opening
    /// paren (skipping whitespace/newlines). This is intentionally a small
    /// scanner rather than a full Rust parser.
    fn parse_authorize_call_targets() -> Vec<String> {
        let needle = "ipc::authorize";
        let mut targets = Vec::new();
        for (_path, text) in collect_shell_source_text() {
            let mut start = 0;
            while let Some(rel) = text[start..].find(needle) {
                let abs = start + rel;
                let after = &text[abs + needle.len()..];
                let after = after.strip_prefix("_in_window").unwrap_or(after);
                let trimmed = after.trim_start();
                if let Some(rest) = trimmed.strip_prefix('(') {
                    if let Some(quoted) = rest.trim_start().strip_prefix('"') {
                        if let Some(end) = quoted.find('"') {
                            targets.push(quoted[..end].to_string());
                        }
                    }
                }
                start = abs + needle.len();
            }
        }
        targets
    }

    /// Every POLICIES entry must have a matching `ipc::authorize("name", ...)`
    /// call somewhere in the shell source tree. Catches the case where a
    /// command is added to POLICIES but the runtime authorize() call is
    /// forgotten (which would make the policy metadata only, with no
    /// enforcement).
    #[test]
    fn every_policy_has_matching_authorize_call_in_shell_source() {
        let targets = parse_authorize_call_targets();
        let target_set: std::collections::HashSet<&str> =
            targets.iter().map(|s| s.as_str()).collect();

        let mut missing = Vec::new();
        for policy in POLICIES {
            // Some POLICIES entries intentionally do not require a runtime
            // authorize() call because they are read-only checks surfaced
            // to the frontend (e.g., `cache_check`). Those are marked here.
            const READ_ONLY_NO_AUTHORIZE: &[&str] = &["cache_check"];
            if READ_ONLY_NO_AUTHORIZE.contains(&policy.command) {
                continue;
            }
            if !target_set.contains(policy.command) {
                missing.push(policy.command);
            }
        }
        assert!(
            missing.is_empty(),
            "POLICIES entries with no matching ipc::authorize(\"...\") call in the shell source \
             (add the call or move the entry to SAFE_NO_POLICY_COMMANDS): {missing:?}"
        );
    }

    /// Conversely, every authorize() call target should correspond to a
    /// POLICIES entry. Catches typos like calling
    /// `ipc::authorize("projcet_save", ...)` against a non-existent policy.
    #[test]
    fn every_authorize_call_targets_a_real_policy() {
        let targets = parse_authorize_call_targets();
        let policy_set: std::collections::HashSet<&str> =
            POLICIES.iter().map(|p| p.command).collect();
        let mut unknown = Vec::new();
        for target in &targets {
            if !policy_set.contains(target.as_str()) {
                unknown.push(target.clone());
            }
        }
        assert!(
            unknown.is_empty(),
            "ipc::authorize(...) calls in the shell source reference commands not in POLICIES: {unknown:?}"
        );
    }

    // ---- Grant enforcement tests ----

    /// All tests that mutate `global_grants()` (the process singleton) must
    /// acquire this lock so they don't race under parallel test execution.
    /// Tests that only construct local `WindowGrants` / `GrantStore` instances
    /// don't need it.
    static GRANT_TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn risk_levels_classify_grant_requirement() {
        // High-impact risks require explicit grants.
        assert!(CommandRisk::ProcessLaunch.requires_explicit_grant());
        assert!(CommandRisk::ExternalAutomation.requires_explicit_grant());
        assert!(CommandRisk::FilesystemMutation.requires_explicit_grant());
        // Lower-impact risks do not (so day-to-day editing stays friction-free).
        assert!(!CommandRisk::ReadOnly.requires_explicit_grant());
        assert!(!CommandRisk::ProjectMutation.requires_explicit_grant());
    }

    #[test]
    fn baseline_grants_cover_high_risk_capabilities() {
        // For the app to function at startup, every capability whose policies
        // include at least one high-risk command must be in the baseline.
        let mut high_risk_caps: std::collections::HashSet<CommandCapability> =
            std::collections::HashSet::new();
        for policy in POLICIES {
            if policy.risk.requires_explicit_grant() {
                high_risk_caps.insert(policy.capability);
            }
        }
        for cap in &high_risk_caps {
            assert!(
                BASELINE_GRANTED_CAPABILITIES.contains(cap),
                "capability {:?} has high-risk policies but is missing from BASELINE_GRANTED_CAPABILITIES; \
                 either add it or accept that those commands will fail at startup",
                cap
            );
        }
    }

    #[test]
    fn authorize_rejects_when_grant_is_revoked() {
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let grants = global_grants();

        // Sanity: with baseline grants, a high-risk authorize succeeds.
        assert!(authorize("cache_prune", CommandCapability::CacheAdmin).is_ok());

        // Revoke the capability for the main window → the call now fails.
        grants.revoke(DEFAULT_WINDOW_LABEL, CommandCapability::CacheAdmin);
        let err = authorize("cache_prune", CommandCapability::CacheAdmin)
            .expect_err("revoked capability should be rejected");
        assert!(
            err.contains("not granted"),
            "expected grant-rejection message, got: {err}"
        );

        // Restore for subsequent tests.
        reset_global_grants_to_baseline();
    }

    #[test]
    fn authorize_succeeds_for_low_risk_even_when_grant_revoked() {
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let grants = global_grants();

        // project_add_images is ProjectMutation risk and ProjectEdit capability.
        let policy =
            policy_for("project_add_images").expect("project_add_images must have a policy");
        assert_eq!(policy.risk, CommandRisk::ProjectMutation);
        assert!(!policy.risk.requires_explicit_grant());

        // Even with ProjectEdit revoked, the call succeeds because
        // ProjectMutation risk does not require a grant.
        grants.revoke(DEFAULT_WINDOW_LABEL, CommandCapability::ProjectEdit);
        assert!(authorize("project_add_images", CommandCapability::ProjectEdit).is_ok());

        reset_global_grants_to_baseline();
    }

    #[test]
    fn grant_store_roundtrips_grant_and_revoke() {
        let store = GrantStore::new();
        assert!(!store.is_granted(CommandCapability::Hooks));
        store.grant(CommandCapability::Hooks);
        assert!(store.is_granted(CommandCapability::Hooks));
        assert!(store.list().contains(&CommandCapability::Hooks));
        store.revoke(CommandCapability::Hooks);
        assert!(!store.is_granted(CommandCapability::Hooks));
    }

    #[test]
    fn per_window_isolation_main_baseline_other_fail_closed() {
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let grants = global_grants();

        // Main window has baseline → high-risk call succeeds.
        assert!(authorize_in_window(
            "cache_prune",
            CommandCapability::CacheAdmin,
            DEFAULT_WINDOW_LABEL
        )
        .is_ok());

        // A non-main window with no entry → fail-closed.
        let err = authorize_in_window(
            "cache_prune",
            CommandCapability::CacheAdmin,
            "preview-window",
        )
        .expect_err("non-main window should be fail-closed");
        assert!(err.contains("preview-window"), "err={err}");

        // Grant CacheAdmin to the preview window → now succeeds.
        grants.grant("preview-window", CommandCapability::CacheAdmin);
        assert!(authorize_in_window(
            "cache_prune",
            CommandCapability::CacheAdmin,
            "preview-window"
        )
        .is_ok());

        // Main window unaffected.
        assert!(authorize_in_window(
            "cache_prune",
            CommandCapability::CacheAdmin,
            DEFAULT_WINDOW_LABEL
        )
        .is_ok());

        reset_global_grants_to_baseline();
    }

    #[test]
    fn window_grants_snapshot_roundtrip_restores_non_main() {
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let grants = global_grants();

        grants.grant("preview-window", CommandCapability::MetadataWrite);
        grants.grant("preview-window", CommandCapability::Hooks);

        let snap = grants.snapshot();
        assert!(snap.iter().any(|(l, _)| l == DEFAULT_WINDOW_LABEL));
        assert!(snap.iter().any(|(l, _)| l == "preview-window"));

        // Apply to a fresh WindowGrants and verify the non-main window restored.
        let fresh = WindowGrants::with_main_baseline();
        fresh.apply_snapshot(&snap);
        assert!(fresh.is_granted("preview-window", CommandCapability::MetadataWrite));
        assert!(fresh.is_granted("preview-window", CommandCapability::Hooks));

        reset_global_grants_to_baseline();
    }

    // ---- Authorization boundary matrix ----

    /// Every [`CommandCapability`] variant. Exhaustiveness is compile-enforced
    /// by [`capability_exhaustiveness_guard`] below (no wildcard arm): adding
    /// a variant breaks the build until this list and the guard are updated.
    const ALL_CAPABILITIES: &[CommandCapability] = &[
        CommandCapability::AppRead,
        CommandCapability::AppAdmin,
        CommandCapability::ProjectEdit,
        CommandCapability::CacheAdmin,
        CommandCapability::ExternalTools,
        CommandCapability::Hooks,
        CommandCapability::MetadataWrite,
        CommandCapability::ExportCreate,
        CommandCapability::FilesystemExport,
        CommandCapability::FileDialog,
        CommandCapability::OpenExternal,
    ];

    /// Compile-time exhaustiveness guard for [`ALL_CAPABILITIES`]: a new
    /// `CommandCapability` variant without an arm here fails to compile.
    #[allow(dead_code)]
    fn capability_exhaustiveness_guard(cap: CommandCapability) -> &'static str {
        match cap {
            CommandCapability::AppRead => "AppRead",
            CommandCapability::AppAdmin => "AppAdmin",
            CommandCapability::ProjectEdit => "ProjectEdit",
            CommandCapability::CacheAdmin => "CacheAdmin",
            CommandCapability::ExternalTools => "ExternalTools",
            CommandCapability::Hooks => "Hooks",
            CommandCapability::MetadataWrite => "MetadataWrite",
            CommandCapability::ExportCreate => "ExportCreate",
            CommandCapability::FilesystemExport => "FilesystemExport",
            CommandCapability::FileDialog => "FileDialog",
            CommandCapability::OpenExternal => "OpenExternal",
        }
    }

    #[test]
    fn all_capabilities_are_enumerated() {
        assert_eq!(
            ALL_CAPABILITIES.len(),
            11,
            "ALL_CAPABILITIES must list every CommandCapability variant; \
             update it (and capability_exhaustiveness_guard) when the enum changes"
        );
        let unique: std::collections::HashSet<CommandCapability> =
            ALL_CAPABILITIES.iter().copied().collect();
        assert_eq!(unique.len(), ALL_CAPABILITIES.len(), "duplicate entries");
        // Every capability that the policies reference is covered by the
        // matrix; combined with the compile-time guard this pins full coverage
        // of the enum.
        for policy in POLICIES {
            assert!(
                ALL_CAPABILITIES.contains(&policy.capability),
                "capability {:?} (policy {}) missing from ALL_CAPABILITIES",
                policy.capability,
                policy.command
            );
        }
    }

    /// The core authorization matrix over a non-main window: for every
    /// capability, a representative command from POLICIES is rejected while
    /// the capability is revoked (when its risk class actually gates on the
    /// grant store) and accepted once granted. See the risk note below for
    /// the capabilities whose policies never gate on grants.
    #[test]
    fn every_capability_matrix_revoked_then_granted_in_non_main_window() {
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let grants = global_grants_for_test();
        const WINDOW: &str = "matrix-window";

        for cap in ALL_CAPABILITIES {
            let candidates: Vec<&CommandPolicy> =
                POLICIES.iter().filter(|p| p.capability == *cap).collect();
            assert!(
                !candidates.is_empty(),
                "capability {cap:?} has no POLICIES entry to exercise"
            );
            // Prefer a representative whose risk actually consults the grant
            // store, so the revoked leg proves something where possible.
            let representative = candidates
                .iter()
                .copied()
                .find(|p| p.risk.requires_explicit_grant())
                .unwrap_or_else(|| candidates[0]);
            let gates_on_grant = representative.risk.requires_explicit_grant();

            // Revoked leg: the window has no entry at all (fail-closed).
            grants.revoke(WINDOW, *cap);
            let result = authorize_in_window(representative.command, *cap, WINDOW);
            if gates_on_grant {
                let err = result.expect_err(&format!(
                    "{} should be rejected in a fresh window while {:?} is revoked",
                    representative.command, cap
                ));
                assert!(
                    err.contains("not granted"),
                    "expected grant-rejection message for {}, got: {err}",
                    representative.command
                );
            } else {
                // Intentional (see CommandRisk::requires_explicit_grant):
                // capabilities whose policies are all ReadOnly /
                // ProjectMutation (AppRead, FileDialog, AppAdmin today) never
                // consult the grant store, so revocation cannot reject them.
                result.unwrap_or_else(|e| {
                    panic!(
                        "low-risk representative {} should pass without a grant in a fresh window: {e}",
                        representative.command
                    )
                });
            }

            // Granted leg.
            grants.grant(WINDOW, *cap);
            assert!(
                authorize_in_window(representative.command, *cap, WINDOW).is_ok(),
                "{} should pass once {:?} is granted in '{WINDOW}'",
                representative.command,
                cap
            );

            // Re-revoke: the gate closes again for grant-gated risks.
            grants.revoke(WINDOW, *cap);
            if gates_on_grant {
                assert!(
                    authorize_in_window(representative.command, *cap, WINDOW).is_err(),
                    "{} should be rejected again after revoking {:?}",
                    representative.command,
                    cap
                );
            }
        }

        reset_global_grants_to_baseline();
    }

    /// Settings-restore path (app_runtime.rs): `snapshot()` →
    /// `apply_snapshot()` into a fresh store must reproduce every non-main
    /// window's grant set exactly, and must never let persistence alter the
    /// main window's baseline.
    #[test]
    fn grant_snapshot_roundtrip_preserves_windows_and_main_baseline() {
        let source = WindowGrants::with_main_baseline();
        source.grant("viewer-a", CommandCapability::MetadataWrite);
        source.grant("viewer-a", CommandCapability::Hooks);
        source.grant("viewer-b", CommandCapability::OpenExternal);
        source.grant("viewer-b", CommandCapability::ExportCreate);
        source.grant("viewer-b", CommandCapability::FilesystemExport);

        let restored = WindowGrants::with_main_baseline();
        restored.apply_snapshot(&source.snapshot());

        for label in ["viewer-a", "viewer-b"] {
            let before: std::collections::HashSet<_> =
                source.list_for_window(label).into_iter().collect();
            let after: std::collections::HashSet<_> =
                restored.list_for_window(label).into_iter().collect();
            assert!(!before.is_empty(), "sanity: {label} should hold grants");
            assert_eq!(before, after, "roundtrip changed grants for {label}");
        }

        // The main window's baseline survives the roundtrip untouched.
        let baseline: std::collections::HashSet<_> =
            BASELINE_GRANTED_CAPABILITIES.iter().copied().collect();
        let restored_main: std::collections::HashSet<_> = restored
            .list_for_window(DEFAULT_WINDOW_LABEL)
            .into_iter()
            .collect();
        assert_eq!(baseline, restored_main);
    }

    /// apply_snapshot deliberately skips the main window: a snapshot that
    /// claims main lost a baseline capability must not re-voke it (the main
    /// window's grants derive from BASELINE_GRANTED_CAPABILITIES plus live
    /// user actions, never from persistence).
    #[test]
    fn apply_snapshot_cannot_alter_main_baseline() {
        let restored = WindowGrants::with_main_baseline();
        let hostile = vec![(
            DEFAULT_WINDOW_LABEL.to_string(),
            vec![CommandCapability::AppAdmin],
        )];
        restored.apply_snapshot(&hostile);

        for cap in BASELINE_GRANTED_CAPABILITIES {
            assert!(
                restored.is_granted(DEFAULT_WINDOW_LABEL, *cap),
                "main window baseline capability {cap:?} was altered by apply_snapshot"
            );
        }
        assert_eq!(
            restored.list_for_window(DEFAULT_WINDOW_LABEL).len(),
            BASELINE_GRANTED_CAPABILITIES.len()
        );
    }

    /// Spawned viewer/secondary windows start with zero grants:
    /// `ensure_main_baseline` (called repeatedly at startup and on first
    /// access) only ever populates "main", and the enforcement path
    /// fail-closes a high-risk command for any other window label.
    #[test]
    fn spawned_window_does_not_inherit_baseline_grants() {
        // Local instance — no global state involved.
        let grants = WindowGrants::with_main_baseline();
        grants.ensure_main_baseline();
        grants.ensure_main_baseline();

        assert_eq!(
            grants.list_for_window("spawned-viewer"),
            Vec::new(),
            "non-main window must start fail-closed"
        );
        for cap in BASELINE_GRANTED_CAPABILITIES {
            assert!(
                !grants.is_granted("spawned-viewer", *cap),
                "non-main window inherited baseline capability {cap:?}"
            );
        }
        // ...and the main window is the only known label beyond the spawned
        // one, with exactly the baseline set.
        let labels = grants.window_labels();
        assert_eq!(labels, vec![DEFAULT_WINDOW_LABEL.to_string()]);

        // Enforcement path on the global singleton: a fresh non-main window
        // cannot run high-risk commands, while policy-only (read) commands
        // still work because their risk never consults the grant store.
        let _guard = GRANT_TEST_SERIAL.lock().unwrap();
        reset_global_grants_to_baseline();
        let global = global_grants_for_test();
        global.ensure_main_baseline();
        assert!(authorize_in_window(
            "cache_prune",
            CommandCapability::CacheAdmin,
            "spawned-viewer"
        )
        .is_err());
        assert!(authorize_in_window(
            "read_text_file",
            CommandCapability::AppRead,
            "spawned-viewer"
        )
        .is_ok());
        reset_global_grants_to_baseline();
    }
    use crate::ipc;

    #[test]
    fn ipc_policy_covers_dangerous_desktop_flows() {
        for command in [
            "cache_prune",
            "external_tools_save_config",
            "job_start_external_tools_handoff",
            "metadata_fix_preview",
            "metadata_fix_apply",
            "job_start_create",
            "job_start_export_bottom_face",
            "job_start_hooks_test",
            "project_save",
            "project_add_images",
            "project_restore_autosave",
        ] {
            assert!(
                ipc::policy_for(command).is_some(),
                "missing IPC policy for {command}"
            );
        }
        assert!(ipc::sensitive_commands().any(|command| command == "metadata_fix_apply"));
        assert_eq!(
            ipc::policy_for("metadata_fix_apply").unwrap().capability,
            ipc::CommandCapability::MetadataWrite
        );
        assert_eq!(
            ipc::policy_for("job_start_hooks_test").unwrap().capability,
            ipc::CommandCapability::Hooks
        );
        assert!(ipc::policy_for("project_save").unwrap().requires_user_path);
        assert!(
            ipc::authorize("metadata_fix_apply", ipc::CommandCapability::MetadataWrite).is_ok()
        );
        assert!(ipc::authorize("metadata_fix_apply", ipc::CommandCapability::Hooks).is_err());
        assert!(ipc::authorize("missing_command", ipc::CommandCapability::Hooks).is_err());
    }
}
