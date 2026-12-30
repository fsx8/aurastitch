import { usePictureState } from "../workbench/picture/pictureState";
import { useViewState } from "../workbench/picture/stage/viewState";
import type { Command, CommandContext } from "./types";

const DETAIL_ZOOM_STEPS = [1, 2, 4, 8];

function detailZoom(snapshot: {
  editor_zoom: number | null;
  editor_detail_active: boolean;
}): number | null {
  if (!snapshot.editor_detail_active || snapshot.editor_zoom === null) return null;
  return snapshot.editor_zoom;
}

export function builtinCommands(): Command[] {
  const cmds: Command[] = [];

  cmds.push({
    id: "app.command_palette",
    title: "Command Palette",
    category: "App",
    keywords: ["commands", "palette", "search"],
    defaultShortcuts: ["Mod+K"],
    run: (ctx) => {
      ctx.actions.palette_open();
    },
  });

  cmds.push({
    id: "app.keyboard_shortcuts",
    title: "Keyboard Shortcuts",
    category: "App",
    keywords: ["keybindings", "shortcuts"],
    // Discoverable via command palette; no default to avoid conflicts.
    run: (ctx) => {
      ctx.actions.shortcuts_open();
    },
  });

  cmds.push({
    id: "help.for_tab",
    title: "Help for current workspace",
    category: "Help",
    keywords: ["help", "docs", "manual"],
    defaultShortcuts: ["F1"],
    run: (ctx) => {
      ctx.actions.help_for_tab();
    },
  });

  cmds.push({
    id: "tools.about",
    title: "About Panobella",
    category: "Help",
    keywords: ["about", "version"],
    run: (ctx) => ctx.actions.about_open(),
  });

  cmds.push({
    id: "project.new",
    title: "New Project",
    category: "Project",
    defaultShortcuts: ["Mod+N"],
    run: (ctx) => ctx.actions.project_new(),
  });

  cmds.push({
    id: "project.open",
    title: "Open Project...",
    category: "Project",
    keywords: ["load"],
    defaultShortcuts: ["Mod+O"],
    run: (ctx) => ctx.actions.project_open_dialog(),
  });

  cmds.push({
    id: "file.open_recent",
    title: "Open Recent",
    category: "Project",
    keywords: ["recent", "history"],
    run: (ctx) => ctx.actions.open_recent(),
  });

  cmds.push({
    id: "project.save",
    title: "Save Project",
    category: "Project",
    defaultShortcuts: ["Mod+S"],
    isEnabled: (ctx) => ctx.getSnapshot().can_save,
    run: (ctx) => ctx.actions.project_save(),
  });

  cmds.push({
    id: "project.save_as",
    title: "Save Project As...",
    category: "Project",
    keywords: ["save", "copy"],
    run: (ctx) => ctx.actions.project_save_as(),
  });

  cmds.push({
    id: "project.apply_template",
    title: "Apply Template...",
    category: "Project",
    keywords: ["recipe", "template", "preset"],
    run: (ctx) => ctx.actions.apply_template(),
  });
  cmds.push({
    id: "project.save_as_template",
    title: "Save as Template...",
    category: "Project",
    keywords: ["template", "preset", "save"],
    run: (ctx) => ctx.actions.save_as_template(),
  });
  cmds.push({
    id: "project.export_ptgui",
    title: "Export PTGui Project...",
    category: "Project",
    keywords: ["ptgui", "pts", "export", "interop"],
    run: (ctx) => ctx.actions.export_ptgui(),
  });
  for (const [id, view] of [
    ["view.source_images_thumbnails", "thumbnails"],
    ["view.source_images_list", "list"],
  ] as const) {
    cmds.push({
      id,
      title: id === "view.source_images_thumbnails" ? "Thumbnail View" : "List View",
      category: "View",
      keywords: ["source images", "view"],
      isEnabled: (ctx) => ctx.getSnapshot().tab === "source_images",
      run: (ctx) => ctx.actions.set_source_images_view(view),
    });
  }
  cmds.push({
    id: "images.reload_from_disk",
    title: "Reload Images from Disk",
    category: "Images",
    keywords: ["reload", "refresh", "reshoot"],
    isEnabled: (ctx) => ctx.getSnapshot().images_count > 0,
    run: (ctx) => ctx.actions.reload_images_from_disk(),
  });
  cmds.push({
    id: "project.reset_alignment",
    title: "Reset Alignment",
    category: "Project",
    keywords: ["reset", "alignment", "unalign"],
    isEnabled: (ctx) => ctx.getSnapshot().has_camera_solution === true,
    run: (ctx) => ctx.actions.reset_alignment(),
  });

  cmds.push({
    id: "file.restore_recovery_point",
    title: "Restore Recovery Point...",
    category: "Project",
    keywords: ["recovery", "autosave", "backup", "restore"],
    isEnabled: (ctx) => ctx.getSnapshot().recovery_available,
    run: (ctx) => ctx.actions.restore_recovery_open(),
  });

  cmds.push({
    id: "project.append",
    title: "Append Project...",
    category: "Project",
    keywords: ["merge", "combine", "interop"],
    run: (ctx) => ctx.actions.project_append_dialog(),
  });

  cmds.push({
    id: "images.import",
    title: "Import Source Files...",
    category: "Images",
    keywords: ["add", "load"],
    defaultShortcuts: ["Mod+I"],
    run: (ctx) => ctx.actions.images_add_dialog(),
  });

  cmds.push({
    id: "workflow.align",
    title: "Align Project",
    category: "Workflow",
    keywords: ["align images", "stitch", "preview"],
    defaultShortcuts: ["Mod+Shift+A"],
    isEnabled: (ctx) => ctx.getSnapshot().can_align,
    run: (ctx) => ctx.actions.job_align(),
  });

  cmds.push({
    id: "workflow.align_to_reference",
    title: "Align To Reference...",
    category: "Workflow",
    keywords: ["reference", "lock", "register"],
    isEnabled: (ctx) => ctx.getSnapshot().can_align,
    run: (ctx) => ctx.actions.project_align_to_reference_dialog(),
  });

  cmds.push({
    id: "workflow.create",
    title: "Render Output",
    category: "Workflow",
    keywords: ["render", "export", "create panorama"],
    defaultShortcuts: ["Mod+Shift+C"],
    isEnabled: (ctx) => ctx.getSnapshot().can_create,
    run: (ctx) => ctx.actions.job_create(),
  });

  // ---- Project ▸ Create Panorama / send-to-batch ----
  cmds.push({
    id: "project.create_panorama",
    title: "Create Panorama",
    category: "Project",
    keywords: ["export", "render", "output"],
    run: (ctx) => ctx.actions.set_tab("create_panorama"),
  });
  cmds.push({
    id: "project.save_and_send_to_batch_stitcher",
    title: "Save and Send to Batch Stitcher",
    category: "Project",
    keywords: ["batch", "queue", "create"],
    isEnabled: (ctx) => ctx.getSnapshot().can_create,
    run: (ctx) => ctx.actions.save_and_send_to_batch_stitcher(),
  });
  cmds.push({
    id: "project.send_temporary_copy",
    title: "Send Temporary Copy to Batch Stitcher",
    category: "Project",
    keywords: ["batch", "queue", "temporary"],
    isEnabled: (ctx) => ctx.getSnapshot().can_create,
    run: (ctx) => ctx.actions.send_temporary_copy_to_batch_stitcher(),
  });

  cmds.push({
    id: "edit.undo",
    title: "Undo",
    category: "Edit",
    defaultShortcuts: ["Mod+Z"],
    isEnabled: (ctx) => ctx.getSnapshot().can_undo,
    run: (ctx) => ctx.actions.undo(),
  });

  cmds.push({
    id: "edit.redo",
    title: "Redo",
    category: "Edit",
    defaultShortcuts: ["Mod+Shift+Z", "Mod+Y"],
    isEnabled: (ctx) => ctx.getSnapshot().can_redo,
    run: (ctx) => ctx.actions.redo(),
  });

  function panelCommand(id: string, title: string, key: string): Command {
    return {
      id: `nav.tab.${id}`,
      title,
      category: "Navigate",
      defaultShortcuts: [key],
      isEnabled: (ctx) => {
        const snap = ctx.getSnapshot();
        const t = snap.tabs.find((t) => t.id === id);
        return !!t?.enabled;
      },
      run: (ctx) => ctx.actions.set_tab(id),
    };
  }

  cmds.push(panelCommand("project_assistant", "Go: Project Assistant", "Mod+1"));
  cmds.push(panelCommand("source_images", "Go: Source Images", "Mod+2"));
  cmds.push(panelCommand("lens_settings", "Go: Lens Settings", "Mod+3"));
  cmds.push(panelCommand("crop", "Go: Crop", "Mod+4"));
  cmds.push(panelCommand("exposure", "Go: Exposure", "Mod+5"));
  cmds.push(panelCommand("preview", "Go: Preview", "Mod+6"));
  cmds.push(panelCommand("create_panorama", "Go: Create Panorama", "Mod+7"));

  cmds.push({
    id: "view.sidebar_toggle",
    title: "Toggle Sidebar",
    category: "View",
    defaultShortcuts: ["Mod+B"],
    run: (ctx) => ctx.actions.sidebar_toggle(),
  });

  // The Picture window's View menu. Without that window they do nothing.
  for (const [mode, title] of [
    ["frame", "Go: Frame"],
    ["photos", "Go: Photos"],
    ["points", "Go: Points"],
    ["seams", "Go: Seams & Masks"],
  ] as const) {
    cmds.push({
      id: `view.mode_${mode}`,
      title,
      category: "View",
      run: () => {
        const state = usePictureState.getState();
        state.setMode(mode);
        if (mode === "seams") state.setSeamScope("panorama");
      },
    });
  }
  cmds.push({
    id: "view.mode_masks",
    title: "Go: Masks",
    category: "View",
    run: () => {
      const state = usePictureState.getState();
      state.setMode("seams");
      state.setSeamScope("photo");
    },
  });
  cmds.push({
    id: "view.photo_borders",
    title: "Borders of the photos",
    category: "View",
    run: () => useViewState.setState((state) => ({ borders: !state.borders })),
  });
  cmds.push({
    id: "view.notes",
    title: "Notes",
    category: "View",
    run: () => useViewState.setState((state) => ({ notes: !state.notes })),
  });

  cmds.push({
    id: "view.control_points_table",
    title: "Control Points Table",
    category: "View",
    keywords: ["cp", "table", "dock"],
    run: (ctx) => ctx.actions.cp_table_toggle(),
  });

  cmds.push({
    id: "view.toggle_preferences",
    title: "Open Settings",
    category: "View",
    keywords: ["preferences"],
    defaultShortcuts: ["Mod+,"],
    run: (ctx) => ctx.actions.settings_open(),
  });

  cmds.push({
    id: "view.reset_layout",
    title: "Reset Layout",
    category: "View",
    run: (ctx) => ctx.actions.layout_reset(),
  });

  // View zoom: routed to the active zoomable surface (the editor detail
  // viewer; the Panorama Editor zooms via its own gestures/toolbar).
  cmds.push({
    id: "view.zoom_in",
    title: "Zoom In",
    category: "View",
    defaultShortcuts: ["Mod+="],
    isEnabled: (ctx) => {
      const zoom = detailZoom(ctx.getSnapshot());
      return zoom !== null && zoom < DETAIL_ZOOM_STEPS[DETAIL_ZOOM_STEPS.length - 1];
    },
    run: (ctx) => ctx.actions.view_zoom("in"),
  });
  cmds.push({
    id: "view.zoom_out",
    title: "Zoom Out",
    category: "View",
    defaultShortcuts: ["Mod+-"],
    isEnabled: (ctx) => {
      const zoom = detailZoom(ctx.getSnapshot());
      return zoom !== null && zoom > DETAIL_ZOOM_STEPS[0];
    },
    run: (ctx) => ctx.actions.view_zoom("out"),
  });
  cmds.push({
    id: "view.zoom_100",
    title: "Zoom 100%",
    category: "View",
    isEnabled: (ctx) => {
      const zoom = detailZoom(ctx.getSnapshot());
      return zoom !== null && zoom !== 1;
    },
    run: (ctx) => ctx.actions.view_zoom("100"),
  });
  cmds.push({
    id: "view.previous_image",
    title: "Previous Source Image",
    category: "View",
    keywords: ["previous", "image", "source"],
    isEnabled: (ctx) => {
      const s = ctx.getSnapshot();
      return s.editor_detail_active && s.editor_visible_source_count > 0;
    },
    run: (ctx) => ctx.actions.editor_detail_prev_source(),
  });
  cmds.push({
    id: "view.next_image",
    title: "Next Source Image",
    category: "View",
    keywords: ["next", "image", "source"],
    isEnabled: (ctx) => {
      const s = ctx.getSnapshot();
      return s.editor_detail_active && s.editor_visible_source_count > 0;
    },
    run: (ctx) => ctx.actions.editor_detail_next_source(),
  });

  cmds.push({
    id: "view.open_external",
    title: "Open Output in Default Application",
    category: "View",
    keywords: ["open", "external", "output"],
    isEnabled: (ctx) => ctx.getSnapshot().has_output,
    run: (ctx) => ctx.actions.open_external_output(),
  });

  // Simple/Advanced radio (E1: switches preferences.ui_mode only).
  cmds.push({
    id: "mode.simple",
    title: "Switch to Simple Mode",
    category: "Project",
    run: (ctx) => ctx.actions.set_ui_mode("simple"),
  });
  cmds.push({
    id: "mode.advanced",
    title: "Switch to Advanced Mode",
    category: "Project",
    run: (ctx) => ctx.actions.set_ui_mode("advanced"),
  });

  // PtWindow frames (E1 placeholders; PE/DV content ships in E4).
  cmds.push({
    id: "windows.main_window",
    title: "Main Window",
    category: "Window",
    run: (ctx) => ctx.actions.windows_main(),
  });
  cmds.push({
    id: "windows.panorama_editor",
    title: "Panorama Editor",
    category: "Window",
    run: (ctx) => ctx.actions.window_toggle("panorama_editor"),
  });
  cmds.push({
    id: "windows.detail_viewer",
    title: "Detail Viewer",
    category: "Window",
    run: (ctx) => ctx.actions.window_toggle("detail_viewer"),
  });

  // Preview routes to the Panorama Editor window (the panel itself
  // does not draw the render). The command passes the stale-solution gate first.
  cmds.push({
    id: "project.preview",
    title: "Preview",
    category: "Project",
    keywords: ["panorama editor", "render"],
    isEnabled: (ctx) => ctx.getSnapshot().can_align,
    run: (ctx) => ctx.actions.preview_open(),
  });

  // ---- Project ▸ Optimize + the Control Points menu ----
  cmds.push({
    id: "project.optimize",
    title: "Optimize",
    category: "Project",
    keywords: ["optimizer", "bundle adjustment", "control points"],
    isEnabled: (ctx) => ctx.getSnapshot().can_align,
    run: (ctx) => ctx.actions.project_optimize(false),
  });
  cmds.push({
    id: "project.initialize_and_optimize",
    title: "Initialize and Optimize",
    category: "Project",
    keywords: ["optimizer", "reset", "control points"],
    isEnabled: (ctx) => ctx.getSnapshot().can_align,
    run: (ctx) => ctx.actions.project_optimize(true),
  });
  cmds.push({
    id: "cp.generate_selected",
    title: "Generate Control Points in Selected Images",
    category: "Control Points",
    keywords: ["generate", "assistant", "detect"],
    isEnabled: (ctx) => ctx.getSnapshot().selected_image_count >= 2,
    run: (ctx) => ctx.actions.cp_generate("selected"),
  });
  cmds.push({
    id: "cp.generate_all",
    title: "Generate Control Points in All Overlapping Images",
    category: "Control Points",
    keywords: ["generate", "assistant", "detect"],
    isEnabled: (ctx) => ctx.getSnapshot().images_count >= 2,
    run: (ctx) => ctx.actions.cp_generate("all"),
  });
  cmds.push({
    id: "cp.delete_all",
    title: "Delete All Control Points",
    category: "Control Points",
    isEnabled: (ctx) => ctx.getSnapshot().images_count > 0,
    run: (ctx) => ctx.actions.cp_delete_all(),
  });
  cmds.push({
    id: "cp.delete_worst",
    title: "Delete Worst Control Point",
    category: "Control Points",
    keywords: ["delete", "residual", "distance"],
    isEnabled: (ctx) => ctx.getSnapshot().images_count > 0,
    run: (ctx) => ctx.actions.cp_delete_worst(),
  });
  for (const pref of ["auto_jump", "link_scrollbars", "auto_add", "auto_contrast"] as const) {
    cmds.push({
      id: `cp.editor.${pref}`,
      title: `Control Points Editor: ${pref.replace(/_/g, " ")}`,
      category: "Control Points",
      keywords: ["editor", "preference", "cp editor"],
      run: (ctx) => ctx.actions.cp_editor_pref_toggle(pref),
    });
  }
  cmds.push({
    id: "tools.control_point_assistant",
    title: "Control Point Assistant",
    category: "Tools",
    keywords: ["assistant", "generate", "analyze"],
    run: (ctx) => ctx.actions.cp_assistant_open(),
  });

  // Tools ▸ Numerical Transform focuses the PE's numerical section.
  cmds.push({
    id: "tools.numerical_transform",
    title: "Numerical Transform",
    category: "Tools",
    keywords: ["numerical", "transform", "yaw", "pitch", "roll"],
    run: (ctx) => ctx.actions.numerical_transform_open(),
  });

  // Dialogs: Lens Database + the recipes rehost.
  cmds.push({
    id: "lens.database_dialog",
    title: "Lens Database",
    category: "Tools",
    keywords: ["lens", "database"],
    run: (ctx) => ctx.actions.lens_database_open(),
  });
  // Camera Database dialog + the Batch Stitcher surface.
  cmds.push({
    id: "tools.camera_database",
    title: "Camera Database",
    category: "Tools",
    keywords: ["camera", "database", "sensor"],
    run: (ctx) => ctx.actions.camera_database_open(),
  });
  cmds.push({
    id: "view.batch_stitcher",
    title: "Batch Stitcher",
    category: "Tools",
    keywords: ["batch", "queue", "stitcher"],
    run: (ctx) => ctx.actions.batch_stitcher_open(),
  });
  cmds.push({
    id: "tools.recipes",
    title: "Recipes",
    category: "Tools",
    keywords: ["recipe", "preset", "panobella"],
    run: (ctx) => ctx.actions.recipes_open(),
  });

  // ---- Tools ▸ Panobella dialog hosts + Open Folder ----
  function panobellaDialogCommand(id: string, title: string, keywords: string[]): void {
    cmds.push({
      id,
      title,
      category: "Tools",
      keywords,
      run: (ctx) => ctx.actions.panobella_dialog_open(dialogIdForCommand(id)),
    });
  }
  function dialogIdForCommand(
    id: string,
  ):
    | "job_history"
    | "diagnostics"
    | "external_tools"
    | "hooks"
    | "plugins_adapters"
    | "cache"
    | "fix_output_metadata" {
    switch (id) {
      case "tools.job_history":
        return "job_history";
      case "tools.diagnostics":
        return "diagnostics";
      case "tools.external_tools":
        return "external_tools";
      case "tools.hooks":
        return "hooks";
      case "tools.plugins_adapters":
        return "plugins_adapters";
      case "tools.cache":
        return "cache";
      default:
        return "fix_output_metadata";
    }
  }
  panobellaDialogCommand("tools.job_history", "Job History", ["jobs", "history", "logs"]);
  panobellaDialogCommand("tools.diagnostics", "Diagnostics", ["validation", "report", "support"]);
  panobellaDialogCommand("tools.external_tools", "External Tools", ["editors", "handoff"]);
  panobellaDialogCommand("tools.hooks", "Hooks", ["automation", "webhooks"]);
  panobellaDialogCommand("tools.plugins_adapters", "Plugins & Adapters", [
    "plugins",
    "adapters",
    "cpgen",
  ]);
  panobellaDialogCommand("tools.cache", "Cache", ["cache", "storage", "prune"]);
  panobellaDialogCommand("tools.fix_output_metadata", "Fix Output Metadata", [
    "metadata",
    "repair",
    "gps",
  ]);
  cmds.push({
    id: "tools.open_project_folder",
    title: "Open Project Folder",
    category: "Tools",
    keywords: ["folder", "explorer", "finder"],
    isEnabled: (ctx) => !!ctx.getSnapshot().project_path,
    run: (ctx) => ctx.actions.open_project_folder(),
  });
  cmds.push({
    id: "tools.open_output_folder",
    title: "Open Output Folder",
    category: "Tools",
    keywords: ["folder", "output", "explorer", "finder"],
    isEnabled: (ctx) => ctx.getSnapshot().has_output,
    run: (ctx) => ctx.actions.open_output_folder(),
  });

  // ---- Images menu ----
  function imagesCommand(
    id: string,
    title: string,
    isEnabled: (ctx: CommandContext) => boolean,
    run: (ctx: CommandContext) => void | Promise<void>,
  ): void {
    cmds.push({ id, title, category: "Images", isEnabled, run });
  }
  imagesCommand(
    "images.remove_selected",
    "Remove Selected Images",
    (ctx) => ctx.getSnapshot().selected_image_count > 0,
    (ctx) => ctx.actions.images_remove_selected(),
  );
  imagesCommand(
    "images.open_containing_folder",
    "Open Containing Folder",
    (ctx) => ctx.getSnapshot().selected_image_count === 1,
    (ctx) => ctx.actions.images_open_containing_folder(),
  );
  imagesCommand(
    "images.select_all",
    "Select All Images",
    (ctx) => ctx.getSnapshot().images_count > 0,
    (ctx) => ctx.actions.images_select("all"),
  );
  imagesCommand(
    "images.select_none",
    "Select No Images",
    (ctx) => ctx.getSnapshot().selected_image_count > 0,
    (ctx) => ctx.actions.images_select("none"),
  );
  imagesCommand(
    "images.select_included",
    "Select Included Images",
    (ctx) => ctx.getSnapshot().images_count > 0,
    (ctx) => ctx.actions.images_select("included"),
  );
  imagesCommand(
    "images.select_excluded",
    "Select Excluded Images",
    (ctx) => ctx.getSnapshot().images_excluded_count > 0,
    (ctx) => ctx.actions.images_select("excluded"),
  );
  imagesCommand(
    "images.move_up",
    "Move Selected Image Up",
    (ctx) => ctx.getSnapshot().selected_image_count === 1,
    (ctx) => ctx.actions.images_move_selected(-1),
  );
  imagesCommand(
    "images.move_down",
    "Move Selected Image Down",
    (ctx) => ctx.getSnapshot().selected_image_count === 1,
    (ctx) => ctx.actions.images_move_selected(1),
  );
  imagesCommand(
    "images.include_selected",
    "Include Selected In Panorama",
    (ctx) => ctx.getSnapshot().selected_image_count > 0,
    (ctx) => ctx.actions.images_set_selected_included(true),
  );
  imagesCommand(
    "images.exclude_selected",
    "Exclude Selected From Panorama",
    (ctx) => ctx.getSnapshot().selected_image_count > 0,
    (ctx) => ctx.actions.images_set_selected_included(false),
  );
  imagesCommand(
    "images.include_only_selected",
    "Include Only Selected",
    (ctx) => ctx.getSnapshot().selected_image_count > 0,
    (ctx) => ctx.actions.images_include_only_selected(),
  );
  imagesCommand(
    "images.include_all_but_selected",
    "Include All But Selected",
    (ctx) =>
      ctx.getSnapshot().selected_image_count > 0 &&
      ctx.getSnapshot().images_count > ctx.getSnapshot().selected_image_count,
    (ctx) => ctx.actions.images_include_all_but_selected(),
  );
  imagesCommand(
    "images.remove_excluded",
    "Remove Excluded Images",
    (ctx) => ctx.getSnapshot().images_excluded_count > 0,
    (ctx) => ctx.actions.images_remove_excluded(),
  );
  imagesCommand(
    "images.sort",
    "Sort Images By Path",
    (ctx) => ctx.getSnapshot().images_count > 1,
    (ctx) => ctx.actions.images_sort(),
  );
  imagesCommand(
    "images.reverse_order",
    "Reverse Image Order",
    (ctx) => ctx.getSnapshot().images_count > 1,
    (ctx) => ctx.actions.images_reverse_order(),
  );

  cmds.push({
    id: "tools.batch_builder",
    title: "Batch Builder",
    category: "Tools",
    keywords: ["batch", "queue"],
    run: (ctx) => ctx.actions.batch_builder_open(),
  });

  // Editor detail viewer commands.
  cmds.push({
    id: "editor.detail.prev_source",
    title: "Detail Viewer: Previous Source",
    category: "Editor",
    defaultShortcuts: ["["],
    isEnabled: (ctx) => {
      const s = ctx.getSnapshot();
      return s.editor_detail_active && s.editor_visible_source_count > 0;
    },
    run: (ctx) => ctx.actions.editor_detail_prev_source(),
  });
  cmds.push({
    id: "editor.detail.next_source",
    title: "Detail Viewer: Next Source",
    category: "Editor",
    defaultShortcuts: ["]"],
    isEnabled: (ctx) => {
      const s = ctx.getSnapshot();
      return s.editor_detail_active && s.editor_visible_source_count > 0;
    },
    run: (ctx) => ctx.actions.editor_detail_next_source(),
  });
  for (const [n, zoom] of [
    ["1", 1],
    ["2", 2],
    ["3", 4],
    ["4", 8],
  ] as const) {
    cmds.push({
      id: `editor.detail.zoom_${zoom}x`,
      title: `Detail Viewer: Zoom ${zoom}x`,
      category: "Editor",
      defaultShortcuts: [n],
      isEnabled: (ctx) => ctx.getSnapshot().editor_detail_active,
      run: (ctx) => ctx.actions.editor_detail_set_zoom(zoom),
    });
  }

  // Ensure stable ordering for predictable conflict resolution.
  cmds.sort((a, b) => {
    const ac = `${a.category}:${a.title}`;
    const bc = `${b.category}:${b.title}`;
    return ac.localeCompare(bc);
  });

  return cmds;
}

export function isCommandEnabled(cmd: Command, ctx: CommandContext): boolean {
  if (!cmd.isEnabled) return true;
  try {
    return !!cmd.isEnabled(ctx);
  } catch {
    return false;
  }
}
