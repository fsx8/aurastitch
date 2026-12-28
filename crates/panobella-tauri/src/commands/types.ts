import type { KeyCombo } from "../shortcuts/keys";
import type { UiMode } from "../uiMode";

export type Command = {
  id: string;
  title: string;
  category: string;
  keywords?: string[];
  defaultShortcuts?: KeyCombo[];
  isEnabled?: (ctx: CommandContext) => boolean;
  run: (ctx: CommandContext) => void | Promise<void>;
};

export type CommandSnapshot = {
  can_save: boolean;
  can_align: boolean;
  can_create: boolean;
  can_undo: boolean;
  can_redo: boolean;
  tab: string;
  tabs: { id: string; label: string; enabled: boolean }[];
  sidebar_visible: boolean;
  palette_open: boolean;
  shortcuts_open: boolean;

  // Editor-only affordances (optional)
  editor_detail_active: boolean;
  editor_visible_source_count: number;

  // Shell affordances
  /** Live detail-viewer zoom level, or null when no zoomable surface is active. */
  editor_zoom: number | null;
  /** A rendered output exists (enables "open in default application"). */
  has_output: boolean;
  /** Recovery points/autosave exist for the current project. */
  recovery_available: boolean;
  /** The Control Points table dock is open. */
  cp_table_open: boolean;
  /** Stale-solution warning: stored solution no longer matches its inputs
   * (backend-computed on the state response). */
  solution_stale: boolean;

  // Images-menu affordances
  /** Number of currently selected source images. */
  selected_image_count: number;
  /** Total source image count. */
  images_count: number;
  /** Number of excluded (disabled) source images. */
  images_excluded_count: number;
  /** Session project path, or null when unsaved (Tools ▸ Open Folder). */
  project_path: string | null;
  /** A stored camera solution exists (enables Reset Alignment). */
  has_camera_solution: boolean;
};

export type PtWindowToggleId = "panorama_editor" | "detail_viewer";

export type CommandActions = {
  // UI
  palette_open: () => void;
  palette_close: () => void;
  shortcuts_open: () => void;
  shortcuts_close: () => void;

  // Navigation
  set_tab: (tab: string) => void;

  // Project
  project_new: () => Promise<void>;
  project_open_dialog: () => Promise<void>;
  project_save: () => Promise<void>;
  project_save_as: () => Promise<void>;
  apply_template: () => void;
  save_as_template: () => void;
  export_ptgui: () => void;
  reset_alignment: () => void;
  reload_images_from_disk: () => void;
  set_source_images_view: (view: "list" | "thumbnails") => void;
  images_add_dialog: () => Promise<void>;
  project_append_dialog: () => Promise<void>;
  project_align_to_reference_dialog: () => Promise<void>;

  // Jobs
  job_align: () => Promise<void>;
  /** Start the final render. The optional path overrides the default output
   * location (the Create Panorama panel's "Output file"); null = default. */
  job_create: (outPath?: string | null) => Promise<void>;
  /** "Save and send to Batch Stitcher": saves the project, queues
   * it as one pending batch job, and opens the Batch Stitcher surface
   * (unless the `close_batch_stitcher_when_done` preference says not to). */
  save_and_send_to_batch_stitcher: () => Promise<void>;
  /** "Send Temporary Copy to Batch Stitcher": snapshots the project
   * without touching the session path, then queues the snapshot. */
  send_temporary_copy_to_batch_stitcher: () => Promise<void>;

  // Undo
  undo: () => Promise<void>;
  redo: () => Promise<void>;

  // Layout
  sidebar_toggle: () => void;
  sidebar_section_toggle: (
    section: "workflow" | "recent_projects" | "jobs" | "preferences",
  ) => void;
  settings_open: () => void;
  layout_reset: () => void;
  cp_table_toggle: () => void;

  // Windows (PtWindow frames)
  windows_main: () => void;
  window_toggle: (id: PtWindowToggleId) => void;

  // Images menu
  images_remove_selected: () => Promise<void>;
  images_open_containing_folder: () => Promise<void>;
  images_select: (mode: "all" | "none" | "included" | "excluded") => void;
  images_move_selected: (delta: -1 | 1) => Promise<void>;
  images_set_selected_included: (included: boolean) => Promise<void>;
  images_include_only_selected: () => Promise<void>;
  images_include_all_but_selected: () => Promise<void>;
  images_remove_excluded: () => Promise<void>;
  images_sort: () => Promise<void>;
  images_reverse_order: () => Promise<void>;

  // Dialogs
  lens_database_open: () => void;
  /** The Camera Database dialog + the Batch Stitcher surface. */
  camera_database_open: () => void;
  batch_stitcher_open: () => void;
  recipes_open: () => void;

  // Focus the PE Numerical transform section (Tools ▸ Numerical Transform)
  numerical_transform_open: () => void;

  // Tools ▸ Panobella dialog hosts + Open Folder entries
  /** Opens one of the seven Tools ▸ Panobella dialog hosts. */
  panobella_dialog_open: (
    id:
      | "job_history"
      | "diagnostics"
      | "external_tools"
      | "hooks"
      | "plugins_adapters"
      | "cache"
      | "fix_output_metadata",
  ) => void;
  /** Tools ▸ Open Folder ▸ Project Folder. */
  open_project_folder: () => Promise<void>;
  /** Tools ▸ Open Folder ▸ Output Folder (the folder holding the latest output). */
  open_output_folder: () => Promise<void>;

  // View
  view_zoom: (mode: "in" | "out" | "100") => Promise<void>;
  open_external_output: () => Promise<void>;

  // Mode / dialogs
  set_ui_mode: (mode: UiMode) => Promise<void>;
  open_recent: () => void;
  restore_recovery_open: () => void;
  about_open: () => void;
  batch_builder_open: () => void;

  // Editor detail viewer
  editor_detail_prev_source: () => Promise<void>;
  editor_detail_next_source: () => Promise<void>;
  editor_detail_set_zoom: (zoom: number) => Promise<void>;

  // Control Points menu + Project ▸ Optimize
  /** Project ▸ Preview, gated by the stale-solution warning. */
  preview_open: () => Promise<void>;
  /** Run the optimizer (`optimizer_run`); initialize drops the stored
   * solution first ("Initialize and Optimize"). */
  project_optimize: (initialize: boolean) => Promise<void>;
  /** Control Points ▸ Generate CP (selected images / all overlapping). */
  cp_generate: (scope: "selected" | "all") => Promise<void>;
  cp_delete_all: () => Promise<void>;
  cp_delete_worst: () => Promise<void>;
  /** Control Points menu CP-editor preference toggles (E6 binds the same
   * store in the Preferences CP Editor tab). */
  cp_editor_pref_toggle: (
    pref: "auto_jump" | "link_scrollbars" | "auto_add" | "auto_contrast",
  ) => void;
  /** Tools ▸ Control Point Assistant: the assistant surface (analyze +
   * regenerate report). */
  cp_assistant_open: () => void;

  // Help
  help_open: (help_id: string) => void;
  help_for_tab: () => void;
};

export type CommandContext = {
  getSnapshot: () => CommandSnapshot;
  actions: CommandActions;
};
