/**
 * Shared menu definition.
 *
 * This tree is the single source of truth for the menu surface: the browser
 * harness renders the in-window menu bar from it (`PtMenuBar`), and
 * `build_app_menu` in `src-tauri/src/app_runtime.rs` is its native mirror.
 *
 * - Command-backed items carry the frontend command-system id; the native menu
 *   emits `menu://command` with the same id prefixed `cmd/`, so every shipped
 *   entry routes through one command system.
 * - Items whose backing ships later are carried `disabled` with
 *   a tooltip; entries not listed here are absent.
 * - `role:` items (cut/copy/paste/minimize...) are performed by the OS/editing
 *   surface and are not command-routed.
 */

export type PtMenuItem = {
  /** Command-system id, or `role:<name>` for OS/editing roles. */
  id: string;
  label: string;
  /** Keymap-style accelerator ("Mod+K"); rendered per platform. */
  accel?: string;
  disabled?: boolean;
  /** Marks a placeholder entry without a backing yet. */
  disabledEpic?: string;
  items?: PtMenuEntry[];
};

export type PtMenuEntry = PtMenuItem | "separator";

export type PtMenu = { id: string; label: string; items: PtMenuEntry[] };

export function isMenuSeparator(entry: PtMenuEntry): entry is "separator" {
  return entry === "separator";
}

export const MENU_TREE: PtMenu[] = [
  {
    id: "file",
    label: "File",
    items: [
      { id: "project.new", label: "New Project", accel: "Mod+N" },
      { id: "project.open", label: "Open Project...", accel: "Mod+O" },
      {
        id: "file.open_recent",
        label: "Open Recent",
        items: [{ id: "file.open_recent", label: "Recent Projects..." }],
      },
      { id: "project.apply_template", label: "Apply Template..." },
      "separator",
      { id: "images.import", label: "Import Images...", accel: "Mod+I" },
      { id: "project.append", label: "Append Project..." },
      "separator",
      { id: "project.save", label: "Save", accel: "Mod+S" },
      { id: "project.save_as", label: "Save As..." },
      // "Save as Template" was hidden once (no backing
      // then); the project_save_as_template command landed 2026-10-02
      // (shared conversion with the CLI's template new --from-project).
      { id: "project.save_as_template", label: "Save as Template..." },
      "separator",
      { id: "workflow.create", label: "Export...", accel: "Mod+Shift+C" },
      { id: "project.export_ptgui", label: "Export PTGui Project..." },
      { id: "file.restore_recovery_point", label: "Restore Recovery Point..." },
      "separator",
      { id: "role:close", label: "Close Window" },
    ],
  },
  {
    id: "edit",
    label: "Edit",
    items: [
      { id: "edit.undo", label: "Undo", accel: "Mod+Z" },
      { id: "edit.redo", label: "Redo", accel: "Mod+Shift+Z" },
      "separator",
      { id: "role:cut", label: "Cut" },
      { id: "role:copy", label: "Copy" },
      { id: "role:paste", label: "Paste" },
      { id: "role:select_all", label: "Select All" },
    ],
  },
  {
    id: "view",
    label: "View",
    items: [
      // Deliberate: zoom_fit/50/25/10 have no backing
      // anywhere (the Panorama Editor has continuous zoom only), so they are
      // not listed. zoom_in/out/100 route live.
      { id: "view.zoom_in", label: "Zoom In", accel: "Mod+=" },
      { id: "view.zoom_out", label: "Zoom Out", accel: "Mod+-" },
      { id: "view.zoom_100", label: "Zoom 100%" },
      "separator",
      { id: "view.previous_image", label: "Previous Image" },
      { id: "view.next_image", label: "Next Image" },
      "separator",
      { id: "view.sidebar_toggle", label: "Toggle Sidebar", accel: "Mod+B" },
    ],
  },
  {
    id: "images",
    label: "Images",
    items: [
      { id: "images.import", label: "Add Images...", accel: "Mod+I" },
      { id: "images.reload_from_disk", label: "Reload from Disk" },
      { id: "images.remove_selected", label: "Remove" },
      // Deliberate: "Replace..." has no
      // backing command (add/remove/reorder only) — hidden rather than carried
      // disabled forever (the same flow exists via Remove + Add).
      { id: "images.open_containing_folder", label: "Open Containing Folder" },
      "separator",
      {
        id: "images.select",
        label: "Select",
        items: [
          { id: "images.select_all", label: "All" },
          { id: "images.select_none", label: "None" },
          "separator",
          { id: "images.select_included", label: "Included Images" },
          { id: "images.select_excluded", label: "Excluded Images" },
        ],
      },
      "separator",
      { id: "images.move_up", label: "Move Up" },
      { id: "images.move_down", label: "Move Down" },
      "separator",
      { id: "images.include_selected", label: "Include In Panorama" },
      { id: "images.exclude_selected", label: "Exclude From Panorama" },
      { id: "images.include_only_selected", label: "Include Only Selected" },
      { id: "images.include_all_but_selected", label: "Include All But Selected" },
      { id: "images.remove_excluded", label: "Remove Excluded Images" },
      "separator",
      { id: "images.sort", label: "Sort" },
      { id: "images.reverse_order", label: "Reverse Order" },
    ],
  },
  {
    id: "control_points",
    label: "Control Points",
    items: [
      // CP-editor preference hosting: the four
      // editor toggles live in cpEditorPreferences (the E6 Preferences CP
      // Editor tab will bind the same store); the panel applies them.
      { id: "cp.editor.auto_jump", label: "Auto Jump" },
      { id: "cp.editor.link_scrollbars", label: "Link Scrollbars" },
      { id: "cp.editor.auto_add", label: "Auto Add" },
      { id: "cp.editor.auto_contrast", label: "Auto Contrast" },
      "separator",
      {
        id: "cp.generate",
        label: "Generate Control Points",
        items: [
          { id: "cp.generate_selected", label: "in Selected Images" },
          { id: "cp.generate_all", label: "in All Overlapping Images" },
        ],
      },
      "separator",
      { id: "cp.delete_all", label: "Delete All Control Points" },
      { id: "cp.delete_worst", label: "Delete Worst Control Point" },
    ],
  },
  {
    id: "project",
    label: "Project",
    items: [
      { id: "workflow.align", label: "Align Images", accel: "Mod+Shift+A" },
      "separator",
      // Optimize runs `optimizer_run` (the thin wrapper over the align
      // solve+persist stage); Initialize drops the stored solution first.
      { id: "project.optimize", label: "Optimize" },
      { id: "project.initialize_and_optimize", label: "Initialize and Optimize" },
      // Preview routes to the Panorama Editor window (quirk — the Preview panel
      // itself does not draw the render; the live canvas lands in E4, the
      // window frame is the E1 placeholder).
      { id: "project.preview", label: "Preview" },
      "separator",
      // Create lands the Create panel (format-audited dropdown) and the
      // send-to-batch flows go live.
      { id: "project.create_panorama", label: "Create Panorama..." },
      { id: "project.save_and_send_to_batch_stitcher", label: "Save and Send to Batch Stitcher" },
      { id: "project.send_temporary_copy", label: "Send Temporary Copy to Batch Stitcher" },
    ],
  },
  {
    id: "tools",
    label: "Tools",
    items: [
      {
        id: "tools.open_folder",
        label: "Open Folder",
        items: [
          // Live over the existing open_containing_folder/open_path
          // commands (project folder; the folder holding the latest output).
          { id: "tools.open_project_folder", label: "Project Folder" },
          { id: "tools.open_output_folder", label: "Output Folder" },
        ],
      },
      "separator",
      { id: "windows.main_window", label: "Main Window" },
      { id: "windows.panorama_editor", label: "Panorama Editor" },
      { id: "windows.detail_viewer", label: "Detail Viewer" },
      { id: "view.control_points_table", label: "Control Points Table" },
      // Routes to the CP assistant surface (analyze/regenerate live in
      // the Project Assistant's step-2 report).
      // Opens the Control Points panel (the wizard rehost removed the
      // assistant report surface; Generate lives in the CP menu).
      { id: "tools.control_point_assistant", label: "Control Point Assistant" },
      // Focuses the Panorama Editor's Numerical transform section.
      { id: "tools.numerical_transform", label: "Numerical Transform" },
      "separator",
      // The Batch Stitcher main-window content surface and the
      // Camera Database dialog are live.
      { id: "view.batch_stitcher", label: "Batch Stitcher" },
      { id: "tools.batch_builder", label: "Batch Builder..." },
      "separator",
      // The Lens Database dialog is live; the Camera Database
      // follows with E6's new persistence.
      { id: "lens.database_dialog", label: "Lens Database" },
      { id: "tools.camera_database", label: "Camera Database" },
      "separator",
      {
        id: "tools.aurastitch",
        label: "AuraStitch",
        items: [
          { id: "app.command_palette", label: "Command Palette...", accel: "Mod+K" },
          { id: "app.keyboard_shortcuts", label: "Keyboard Shortcuts..." },
          "separator",
          // Recipes moved out of the old Project Assistant landing
          // surface; the dialog polish (proper modal chrome) is E7.
          { id: "tools.recipes", label: "Recipes..." },
          "separator",
          // The seven dialog hosts are live (each opens a modal dialog
          // hosting the existing panel content; §3.1 integration map).
          { id: "tools.job_history", label: "Job History" },
          { id: "tools.diagnostics", label: "Diagnostics" },
          { id: "tools.external_tools", label: "External Tools" },
          { id: "tools.hooks", label: "Hooks" },
          { id: "tools.plugins_adapters", label: "Plugins & Adapters" },
          { id: "tools.cache", label: "Cache" },
          { id: "tools.fix_output_metadata", label: "Fix Output Metadata" },
        ],
      },
      "separator",
      { id: "view.toggle_preferences", label: "Preferences...", accel: "Mod+," },
    ],
  },
  {
    id: "window",
    label: "Window",
    items: [
      { id: "role:minimize", label: "Minimize" },
      { id: "role:zoom", label: "Zoom" },
    ],
  },
  {
    id: "help",
    label: "Help",
    items: [
      { id: "help.for_tab", label: "Help for This Window", accel: "F1" },
      { id: "tools.about", label: "About AuraStitch" },
    ],
  },
];
