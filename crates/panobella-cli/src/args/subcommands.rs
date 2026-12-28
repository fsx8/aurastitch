//! The subcommand enums of the command families that `Command` nests.

use super::*;

#[derive(Subcommand, Debug)]
pub(crate) enum MetricsCommand {
    /// Compare two run reports and print deltas as JSON.
    Compare {
        /// Baseline run report JSON path.
        #[arg(long)]
        baseline: PathBuf,

        /// Candidate run report JSON path.
        #[arg(long)]
        candidate: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum ConfigCommand {
    /// Print resolved configuration paths and managed defaults status.
    Show {
        /// Print as JSON (default: false).
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum ExternalToolsCommand {
    /// Write a default external tools config file.
    Init {
        /// Where to write the config (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Overwrite if the file already exists.
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// Print the current external tools config JSON.
    List {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,
    },

    /// Export the current config to a file (shareable presets).
    Export {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Output JSON path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Import presets/editors from a file into the current config.
    Import {
        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Input JSON path.
        #[arg(long)]
        input: PathBuf,

        /// Merge by id (default: true). If false, replaces the config.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        merge: bool,
    },

    /// Run a handoff preset: export (final or layers) and optionally open in the editor.
    Handoff {
        /// Project JSON to render.
        #[arg(long)]
        project: PathBuf,

        /// Preset id (or name) from the external tools config.
        #[arg(long)]
        preset: String,

        /// Config path (defaults to the user config dir).
        #[arg(long)]
        config: Option<PathBuf>,

        /// Override output directory.
        #[arg(long)]
        out_dir: Option<PathBuf>,

        /// Do not launch the external editor/viewer.
        #[arg(long, default_value_t = false)]
        no_open: bool,

        /// Do not execute; print the planned actions as JSON.
        #[arg(long, default_value_t = false)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum HooksCommand {
    /// Write a default hooks config file.
    Init {
        /// Write the per-user hooks config (default when no other target is provided).
        #[arg(long, default_value_t = false)]
        user: bool,

        /// Write the per-project hooks config for this project.json.
        #[arg(long)]
        project: Option<PathBuf>,

        /// Explicit output path override (highest priority).
        #[arg(long)]
        path: Option<PathBuf>,

        /// Overwrite if the file already exists.
        #[arg(long, default_value_t = false)]
        force: bool,
    },

    /// Print hooks config JSON.
    List {
        /// Read the per-user hooks config.
        #[arg(long, default_value_t = false)]
        user: bool,

        /// Read the per-project hooks config for this project.json.
        #[arg(long)]
        project: Option<PathBuf>,

        /// Explicit config path override (highest priority).
        #[arg(long)]
        path: Option<PathBuf>,
    },
}

#[derive(Parser, Debug, Clone)]
pub(crate) struct OpenArgs {
    /// File or directory path to open.
    pub(crate) path: PathBuf,

    /// Open the containing folder instead of the file itself.
    #[arg(long, default_value_t = false)]
    pub(crate) containing_folder: bool,

    /// Print the resolved path and exit.
    #[arg(long, default_value_t = false)]
    pub(crate) print: bool,
}

#[derive(Subcommand, Debug)]
pub(crate) enum CacheCommand {
    Stats,
    /// Validate cache integrity (checksums/metadata). Optionally delete corrupt entries.
    Check {
        /// If set, corrupt entries are deleted so they can be recomputed.
        #[arg(long, default_value_t = false)]
        fix: bool,
    },
    Prune {
        /// Maximum cache size in megabytes.
        #[arg(long, default_value_t = 1024)]
        max_mb: u64,
    },
    /// Validate + purge corrupt entries, then recompute key pipeline stages for a project.
    Repair {
        /// Project JSON to use when recomputing missing/corrupt nodes.
        #[arg(long)]
        project: PathBuf,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReviewAnnotationConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
    DuplicateIncoming,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ReviewSettingsConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ReviewCommand {
    /// Export a small offline review bundle (preview.png + annotations.json + settings.json).
    Export {
        /// Project JSON to export from.
        #[arg(long)]
        project: PathBuf,

        /// Output zip path.
        #[arg(long)]
        out: PathBuf,

        /// Cache directory to use while rendering preview.
        /// Defaults to .panobella-cache next to the project.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend used for generating the preview: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Override created_at (RFC3339) for deterministic exports/tests.
        #[arg(long)]
        created_at: Option<String>,

        /// Include settings.json (editor/metadata/overlays) in the bundle (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        include_settings: bool,

        /// Include editor_ui.overlays in settings.json (default: false).
        #[arg(long, default_value_t = false)]
        include_overlays: bool,
    },

    /// Import a review bundle into a project, merging annotations and (optionally) settings.
    Import {
        /// Project JSON to merge into.
        #[arg(long)]
        project: PathBuf,

        /// Review bundle zip exported by `panobella review export`.
        #[arg(long)]
        bundle: PathBuf,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Do not write any changes.
        #[arg(long, default_value_t = false)]
        dry_run: bool,

        /// If set, allow importing a bundle whose base digest does not match the target project.
        ///
        /// Default: false (refuse; prevents importing feedback into the wrong project).
        #[arg(long, default_value_t = false)]
        ignore_base_digest: bool,

        /// Conflict mode for annotations (default: fail).
        #[arg(long, value_enum, default_value_t = ReviewAnnotationConflictMode::Fail)]
        annotation_on_conflict: ReviewAnnotationConflictMode,

        /// If set, apply deletes from incoming tombstones.
        #[arg(long, default_value_t = false)]
        apply_annotation_deletes: bool,

        /// Apply editor settings from settings.json (pixel-affecting; default: false).
        #[arg(long, default_value_t = false)]
        apply_editor: bool,

        /// Apply metadata from settings.json (non-pixel; default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        apply_metadata: bool,

        /// Apply editor_ui.overlays from settings.json (UI-only; default: false).
        #[arg(long, default_value_t = false)]
        apply_overlays: bool,

        /// Conflict mode for settings merges (default: fail).
        #[arg(long, value_enum, default_value_t = ReviewSettingsConflictMode::Fail)]
        settings_on_conflict: ReviewSettingsConflictMode,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppendIdConflictMode {
    #[default]
    Fail,
    RenameIncoming,
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppendSettingsConflictMode {
    #[default]
    Fail,
    KeepLocal,
    TakeIncoming,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ProjectCommand {
    /// Append one project into another (merge images/assets/settings).
    Append {
        /// Destination/base project JSON to modify.
        #[arg(long)]
        dst: PathBuf,

        /// Incoming project JSON to append.
        #[arg(long)]
        incoming: PathBuf,

        /// Output project JSON (defaults to dst, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Conflict strategy for duplicate IDs (default: fail).
        #[arg(long, value_enum, default_value_t = AppendIdConflictMode::Fail)]
        id_conflict: AppendIdConflictMode,

        /// Conflict strategy for differing settings (default: fail).
        #[arg(long, value_enum, default_value_t = AppendSettingsConflictMode::Fail)]
        settings_conflict: AppendSettingsConflictMode,
    },

    /// Add images to an existing project.
    AddImages {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Image paths to add.
        #[arg(required = true)]
        images: Vec<PathBuf>,

        /// Keep existing alignment by locking the existing image prefix.
        #[arg(long, default_value_t = false)]
        keep_existing_alignment: bool,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Set a reference image and optional alignment/exposure constraints.
    AlignToReference {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Reference image id.
        #[arg(long)]
        reference_image_id: u32,

        /// Lock the reference image pose (panorama) / use it as planar reference (planar).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        lock_pose: bool,

        /// Lock exposure to the reference image.
        #[arg(long, default_value_t = false)]
        lock_exposure: bool,

        /// Validate by running an alignment-only BA pass.
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        validate: bool,

        /// Cache directory to use for validation.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend used for validation: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Output project JSON (defaults to input path, modifying in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum TemplateCommand {
    /// Write a template JSON from defaults (or from a project).
    New {
        #[arg(long)]
        out: PathBuf,

        #[arg(long, default_value = "template")]
        name: String,

        #[arg(long)]
        from_project: Option<PathBuf>,

        #[arg(long, default_value = "0.1.0")]
        app_version_min: String,
    },

    /// Apply a template to a project (in-place).
    Apply {
        #[arg(long)]
        template: PathBuf,

        #[arg(long)]
        project: PathBuf,
    },

    /// Compute an alignment lock from a project and store it in a template.
    ///
    /// This runs alignment/BA for the given project and records the resulting camera seeds and
    /// connected-pair graph into `template.settings.sequence.alignment_lock`.
    LockAlignmentFromProject {
        /// Template JSON to update.
        #[arg(long)]
        template: PathBuf,

        /// Project JSON to align and snapshot.
        #[arg(long)]
        project: PathBuf,

        /// Output template JSON path (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,

        /// Cache directory (defaults to <project_dir>/.panobella-cache).
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// BA backend: in-process|noop (default: in-process).
        #[arg(long, default_value = "in-process")]
        ba_backend: String,

        /// Enable sequence mode in the template (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        enable: bool,
    },

    /// List templates from managed + user template directories.
    ListProvisioned {
        /// Print as JSON (default: false).
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum RecipeCommand {
    /// List built-in recipes shipped with this build.
    ListBuiltin,

    /// Export a built-in recipe JSON to disk.
    ExportBuiltin {
        /// Built-in recipe id (see `list-builtin`).
        #[arg(long)]
        id: String,

        #[arg(long)]
        out: PathBuf,
    },

    /// Write a new recipe JSON from defaults (or from a project).
    New {
        #[arg(long)]
        out: PathBuf,

        #[arg(long, default_value = "recipe")]
        name: String,

        /// Stable id (recommended for sharing/versioning).
        #[arg(long, default_value = "custom")]
        id: String,

        #[arg(long)]
        from_project: Option<PathBuf>,

        /// Short markdown explanation.
        #[arg(long, default_value = "")]
        explanation_md: String,

        #[arg(long, default_value = "0.1.0")]
        app_version_min: String,
    },

    /// Apply a recipe to a project (in-place), writing a reversible backup.
    Apply {
        /// Recipe JSON to apply.
        #[arg(long)]
        recipe: PathBuf,

        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// If set, do not write a backup file.
        #[arg(long, default_value_t = false)]
        no_backup: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum LensProfileCommand {
    /// List lens profiles embedded in a project.
    List {
        /// Project JSON to read.
        #[arg(long)]
        project: PathBuf,
    },

    /// Create a new lens profile asset from a lens group.
    CreateFromLensGroup {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens group id to snapshot.
        #[arg(long)]
        lens_group_id: String,

        /// Profile name.
        #[arg(long)]
        name: String,

        /// Stable profile id (defaults to a random UUID).
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Apply a lens profile to a lens group (copies parameters into lens_groups).
    Apply {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens group id to update.
        #[arg(long)]
        lens_group_id: String,

        /// Lens profile id to apply.
        #[arg(long)]
        profile_id: String,

        /// Lock the binding so it will not auto-sync.
        #[arg(long, default_value_t = false)]
        lock: bool,

        /// Copy intrinsics + distortion (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        intrinsics: bool,

        /// Copy lens locks + priors (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        locks_priors: bool,

        /// Copy vignetting + chromatic aberration (default: true).
        #[arg(long, action = clap::ArgAction::Set, default_value_t = true)]
        photometric: bool,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import a profile from an OpenCV calibration JSON file.
    ImportOpenCv {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Input OpenCV calibration JSON path.
        #[arg(long)]
        input: PathBuf,

        /// Profile name.
        #[arg(long)]
        name: String,

        /// Stable profile id (defaults to a random UUID).
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Import a profile from an Panobella exchange lens profile JSON file.
    ImportPanobella {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Input Panobella exchange profile path (`*.panobella-lens-profile.json`).
        #[arg(long)]
        input: PathBuf,

        /// Optional profile name override.
        #[arg(long)]
        name: Option<String>,

        /// Optional stable profile id override.
        #[arg(long)]
        id: Option<String>,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Export a profile to an exchange file (Panobella) or OpenCV calibration JSON.
    Export {
        /// Project JSON to read.
        #[arg(long)]
        project: PathBuf,

        /// Lens profile id to export.
        #[arg(long)]
        profile_id: String,

        /// Export format: panobella|opencv (default: panobella).
        #[arg(long, default_value = "panobella")]
        format: String,

        /// Output file path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Remove a lens profile from a project (bindings are left intact).
    Remove {
        /// Project JSON to modify.
        #[arg(long)]
        project: PathBuf,

        /// Lens profile id to remove.
        #[arg(long)]
        profile_id: String,

        /// Output project JSON (defaults to in-place).
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum CameraDbCommand {
    /// Print the resolved global camera DB path.
    Path,

    /// Print the current global camera DB JSON.
    Show,

    /// Write the built-in seed camera DB to a path.
    ExportSeed {
        #[arg(long)]
        out: PathBuf,
    },

    /// Replace the global camera DB from a JSON file.
    Replace {
        #[arg(long)]
        input: PathBuf,
    },

    /// Re-apply the global camera DB to a project.
    ApplyProject {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        out: Option<PathBuf>,

        #[arg(long)]
        image_id: Vec<u32>,

        /// Allow the model-only camera DB fallback, which can apply sensor
        /// data recorded under a different make after the make+model lookup
        /// missed. Off by default.
        #[arg(long)]
        allow_model_only_fallback: bool,
    },

    /// List camera DB entries (merged user + bundled factory view) with a
    /// provenance source column.
    List {
        /// Restrict the listing by entry origin: all|user|factory.
        #[arg(long, default_value = "all")]
        source: String,
    },
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)] // clap subcommand enum, built once at startup
pub(crate) enum LensDbCommand {
    /// Print the resolved global lens DB path.
    Path,

    /// Print the current global lens DB JSON.
    Show,

    /// Replace the global lens DB from a JSON file.
    Replace {
        #[arg(long)]
        input: PathBuf,
    },

    /// Preview the auto-match outcome for a lens group.
    AutoMatch {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,
    },

    /// Apply the auto-match outcome to a project, or persist a no-match decision.
    ApplyAutoMatch {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,

        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Preview or save a lens-group calibration into the global lens DB.
    SaveFromGroup {
        #[arg(long)]
        project: PathBuf,

        #[arg(long)]
        lens_group_id: String,

        #[arg(long)]
        entry_stable_id: String,

        #[arg(long)]
        display_name: Option<String>,

        #[arg(long)]
        camera_make: Option<String>,

        #[arg(long)]
        camera_model: Option<String>,

        #[arg(long)]
        lens_model: Option<String>,

        #[arg(long)]
        lens_alias: Vec<String>,

        #[arg(long)]
        variant_stable_id: String,

        #[arg(long)]
        replace: bool,

        #[arg(long)]
        focal_length_mm: Option<f64>,

        #[arg(long, default_value_t = 0.75)]
        focal_length_tolerance_mm: f64,

        #[arg(long)]
        orientation: Option<u8>,

        #[arg(long)]
        focus_distance_m: Option<f64>,

        #[arg(long, default_value_t = 0.25)]
        focus_distance_tolerance_m: f64,

        #[arg(long)]
        sample_count: Option<u32>,

        #[arg(long)]
        mean_reprojection_error_px: Option<f64>,

        #[arg(long)]
        confidence_score: Option<f64>,

        #[arg(long)]
        recommendation: Option<String>,

        #[arg(long, default_value_t = false)]
        confirm: bool,
    },

    /// Restore a saved backup variant in the global lens DB.
    RestoreBackup {
        #[arg(long)]
        backup_id: String,
    },

    /// List lens DB entries (merged user + bundled factory view) with a
    /// provenance source column.
    List {
        /// Restrict the listing by entry origin: all|user|factory.
        #[arg(long, default_value = "all")]
        source: String,
    },

    /// Import lens entries from a PTGui lens-database document (`.ptglensdb`,
    /// `com.ptgui.lensdatabase` JSON).
    ///
    /// The importer is read-only: without `--confirm` this prints the import
    /// report only. With `--confirm`, imported entries are appended to the
    /// global user lens DB; stable IDs that already exist are skipped, so
    /// re-importing the same file is idempotent.
    #[command(name = "import-ptgui")]
    ImportPtGui {
        /// PTGui lens-database file to read.
        #[arg(long)]
        input: PathBuf,

        /// Append the imported entries to the global user lens DB.
        #[arg(long, default_value_t = false)]
        confirm: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum SampleCommand {
    /// Create the tiny offline tutorial project (images + project.json).
    TutorialTiny {
        #[arg(long)]
        out_dir: PathBuf,
    },

    /// Create a small smoke pack (multiple tiny sample projects).
    SmokePackTiny {
        #[arg(long)]
        out_dir: PathBuf,
    },
}
