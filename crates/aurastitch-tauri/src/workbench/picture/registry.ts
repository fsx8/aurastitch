/** The modes and groups of the Picture window, and which old panel stands in
 * for each until it has content of its own. */

import type React from "react";
import { k } from "../../i18n";
import type { UiModeTabId } from "../../uiMode";
import {
  FrameIcon,
  LensIcon,
  MasksIcon,
  PhotosIcon,
  PointsIcon,
  SeamsIcon,
  ToneIcon,
  type PictureIconProps,
} from "./icons";
import type { PictureGroup, PictureMode } from "./pictureState";

type Icon = (props: PictureIconProps) => React.JSX.Element;

export type ModeEntry = {
  id: PictureMode;
  /** Key for `tr`. */
  title: string;
  icon: Icon;
  /** Old panels in the column's place; empty when the mode has its own. */
  panels: UiModeTabId[];
  /** Old panels whose content the mode has taken over. */
  replaces?: UiModeTabId[];
};

export type GroupEntry = {
  id: PictureGroup;
  title: string;
  icon: Icon | null;
  panels: UiModeTabId[];
};

export const MODES: readonly ModeEntry[] = [
  { id: "frame", title: k("Frame"), icon: FrameIcon, panels: [] },
  {
    id: "photos",
    title: k("Photos"),
    icon: PhotosIcon,
    panels: [],
    replaces: ["source_images", "image_parameters"],
  },
  { id: "points", title: k("Points"), icon: PointsIcon, panels: ["control_points"] },
  { id: "seams", title: k("Seams"), icon: SeamsIcon, panels: [] },
  { id: "masks", title: k("Masks"), icon: MasksIcon, panels: [] },
];

export const GROUPS: Record<PictureGroup, GroupEntry> = {
  colour: { id: "colour", title: k("Colour and tone"), icon: ToneIcon, panels: ["exposure"] },
  blending: { id: "blending", title: k("Blending"), icon: SeamsIcon, panels: ["exposure"] },
  alignment: {
    id: "alignment",
    title: k("Alignment"),
    icon: PointsIcon,
    panels: ["optimizer", "project_settings"],
  },
  lens: { id: "lens", title: k("Lens and camera"), icon: LensIcon, panels: ["lens_settings"] },
  export: {
    id: "export",
    title: k("Export"),
    icon: null,
    panels: ["create_panorama", "preview", "metadata"],
  },
  batch: {
    id: "batch",
    title: k("Several panoramas"),
    icon: null,
    panels: ["batch_stitcher", "batch_builder"],
  },
};

/** The rows under the settings of Frame, and under those of Seams and Masks. */
export const FRAME_GROUPS: readonly PictureGroup[] = ["colour", "blending", "alignment", "lens"];
export const BLEND_GROUPS: readonly PictureGroup[] = ["blending"];

export type Place = { kind: "mode"; id: PictureMode } | { kind: "group"; id: PictureGroup };

/** Where the content of an old panel is found in this window. */
export function placeForTab(tab: UiModeTabId): Place {
  if (tab === "mask") return { kind: "mode", id: "masks" };
  for (const mode of MODES) {
    if (mode.panels.includes(tab) || mode.replaces?.includes(tab))
      return { kind: "mode", id: mode.id };
  }
  for (const group of Object.values(GROUPS)) {
    if (group.panels.includes(tab)) return { kind: "group", id: group.id };
  }
  return { kind: "mode", id: "frame" };
}

/** The old panels of what the column shows, and the one that is open. */
export function openPanel(
  mode: PictureMode,
  group: PictureGroup | null,
  legacyTab: string | null,
): { panels: UiModeTabId[]; open: UiModeTabId | null } {
  const panels = group
    ? GROUPS[group].panels
    : (MODES.find((entry) => entry.id === mode)?.panels ?? []);
  const open = panels.find((panel) => panel === legacyTab) ?? panels[0] ?? null;
  return { panels, open };
}
