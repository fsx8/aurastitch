import type { UiModeTabId } from "../uiMode";

export type HelpId =
  | "window.picture"
  | "tab.assistant"
  | "tab.batch_center"
  | "tab.batch_builder"
  | "tab.diagnostics"
  | "tab.source_images"
  | "tab.masking"
  | "tab.retouch"
  | "tab.photometric"
  | "tab.lens_profiles"
  | "tab.editor"
  | "tab.export"
  | "tool.control_point_assistant"
  | "help.compatibility_matrix"
  | "help.compatibility_outputs"
  | "help.compatibility_interop"
  | "help.compatibility_validation";

export type HelpTarget = {
  docPath: string;
  anchor?: string;
  title?: string;
};

// Canonical help registry for major tabs/tools.
// NOTE: `satisfies Record<...>` makes missing keys a build-time error.
export const HELP_REGISTRY: Record<HelpId, HelpTarget> = {
  "window.picture": { docPath: "docs/cookbook/main_window.md", title: "The main window" },
  "tab.assistant": {
    docPath: "docs/cookbook/assistant.md",
    title: "Project Assistant & Optimizer",
  },
  "tab.batch_center": { docPath: "docs/cookbook/batch_center.md", title: "Batch Stitcher" },
  "tab.batch_builder": { docPath: "docs/cookbook/batch_builder.md", title: "Batch Builder" },
  "tab.diagnostics": { docPath: "docs/cookbook/diagnostics.md", title: "Diagnostics Workspace" },
  "tab.source_images": {
    docPath: "docs/cookbook/source_images.md",
    title: "Source Images & Align",
  },
  "tab.masking": { docPath: "docs/cookbook/masks.md", title: "Control Points & Masking" },
  "tab.retouch": { docPath: "docs/cookbook/patches.md", title: "Image Parameters & Patches" },
  "tab.photometric": { docPath: "docs/cookbook/photometric.md", title: "Exposure & Photometric" },
  "tab.lens_profiles": {
    docPath: "docs/cookbook/lens_profiles.md",
    title: "Lens Settings & Profiles",
  },
  "tab.editor": { docPath: "docs/cookbook/editor.md", title: "Panorama Editor & Crop" },
  "tab.export": { docPath: "docs/cookbook/export.md", title: "Create & Export" },
  "tool.control_point_assistant": {
    docPath: "docs/cookbook/assistant.md",
    anchor: "control-point-assistant",
    title: "Control Point Assistant",
  },
  "help.compatibility_matrix": {
    docPath: "docs/compatibility/compatibility_matrix.json",
    title: "Compatibility Matrix",
  },
  "help.compatibility_outputs": {
    docPath: "docs/compatibility/compatibility_matrix.json",
    anchor: "compat-outputs",
    title: "Compatibility Outputs",
  },
  "help.compatibility_interop": {
    docPath: "docs/compatibility/compatibility_matrix.json",
    anchor: "compat-interop",
    title: "Compatibility Interop",
  },
  "help.compatibility_validation": {
    docPath: "docs/compatibility/compatibility_matrix.json",
    anchor: "compat-validation",
    title: "Compatibility Validation",
  },
} as const satisfies Record<HelpId, HelpTarget>;

export const TAB_HELP_ID = {
  project_assistant: "tab.assistant",
  source_images: "tab.source_images",
  lens_settings: "tab.lens_profiles",
  crop: "tab.editor",
  mask: "tab.masking",
  image_parameters: "tab.retouch",
  control_points: "tab.masking",
  optimizer: "tab.assistant",
  exposure: "tab.photometric",
  project_settings: "tab.assistant",
  preview: "tab.editor",
  metadata: "tab.export",
  create_panorama: "tab.export",
  batch_builder: "tab.batch_builder",
  batch_stitcher: "tab.batch_center",
} as const satisfies Record<UiModeTabId, HelpId>;

export function helpIdForTab(tab: UiModeTabId): HelpId {
  return TAB_HELP_ID[tab];
}
