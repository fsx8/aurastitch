import type { ComponentType } from "react";
import { isSimpleModePanel } from "../../app/hooks/useUiModeGate";
import type { PanobellaProjectV1 } from "../../app/types";
import type { I18nVars } from "../../i18n";
import type { UiMode, UiModeTabId } from "../../uiMode";
import type { PtIconProps } from "../icons";
import {
  SidebarAssistantIcon,
  SidebarControlPointsIcon,
  SidebarCreatePanoramaIcon,
  SidebarCropIcon,
  SidebarExposureIcon,
  SidebarImageParametersIcon,
  SidebarLensSettingsIcon,
  SidebarMaskIcon,
  SidebarMetadataIcon,
  SidebarOptimizerIcon,
  SidebarPreviewIcon,
  SidebarProjectSettingsIcon,
  SidebarSourceImagesIcon,
} from "../icons";

/**
 * The static sidebar: the panel order never changes
 * with project state — panels whose content needs images only become disabled
 * while `images.length === 0` (plan rule: sidebar order static). "mask" is
 * the Mask panel; it sits between Crop and Image
 * Parameters.
 */
export type PtPanelDef = {
  id: UiModeTabId;
  label: string;
  icon: ComponentType<PtIconProps>;
  needsImages: boolean;
};

export const PT_PANELS: PtPanelDef[] = [
  {
    id: "project_assistant",
    label: "Project Assistant",
    icon: SidebarAssistantIcon,
    needsImages: false,
  },
  {
    id: "source_images",
    label: "Source Images",
    icon: SidebarSourceImagesIcon,
    needsImages: false,
  },
  { id: "lens_settings", label: "Lens Settings", icon: SidebarLensSettingsIcon, needsImages: true },
  { id: "crop", label: "Crop", icon: SidebarCropIcon, needsImages: true },
  { id: "mask", label: "Mask", icon: SidebarMaskIcon, needsImages: true },
  {
    id: "image_parameters",
    label: "Image Parameters",
    icon: SidebarImageParametersIcon,
    needsImages: true,
  },
  {
    id: "control_points",
    label: "Control Points",
    icon: SidebarControlPointsIcon,
    needsImages: true,
  },
  { id: "optimizer", label: "Optimizer", icon: SidebarOptimizerIcon, needsImages: true },
  { id: "exposure", label: "Exposure", icon: SidebarExposureIcon, needsImages: true },
  {
    id: "project_settings",
    label: "Project Settings",
    icon: SidebarProjectSettingsIcon,
    needsImages: false,
  },
  { id: "preview", label: "Preview", icon: SidebarPreviewIcon, needsImages: true },
  { id: "metadata", label: "Metadata", icon: SidebarMetadataIcon, needsImages: true },
  {
    id: "create_panorama",
    label: "Create Panorama",
    icon: SidebarCreatePanoramaIcon,
    needsImages: true,
  },
];

export type PtPanelState = {
  id: UiModeTabId;
  label: string;
  icon: ComponentType<PtIconProps>;
  enabled: boolean;
};

export function buildPtPanels(
  project: PanobellaProjectV1 | null | undefined,
  tr: (key: string, vars?: I18nVars) => string,
  uiMode: UiMode = "advanced",
): PtPanelState[] {
  const hasImages = !!project && project.images.length > 0;
  // Simple mode: the reduced Project-Assistant-centric sidebar shows
  // the wizard flow surfaces only.
  const visible = PT_PANELS.filter((panel) => uiMode !== "simple" || isSimpleModePanel(panel.id));
  return visible.map((panel) => ({
    id: panel.id,
    label: tr(panel.label),
    icon: panel.icon,
    enabled: !panel.needsImages || hasImages,
  }));
}
