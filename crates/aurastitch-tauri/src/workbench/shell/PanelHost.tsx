import React from "react";
import { useTr } from "../../i18n";
import type { UiModeTabId } from "../../uiMode";
import type { CommandActions } from "../../commands/types";
import { BatchStitcherSurface } from "../surfaces/BatchStitcherSurface";
import { ControlPointsPanel } from "../panels/ControlPointsPanel";
import { CreatePanoramaPanel } from "../panels/CreatePanoramaPanel";
import { CropPanel } from "../panels/CropPanel";
import { ExposurePanel } from "../panels/ExposurePanel";
import { ImageParametersPanel } from "../panels/ImageParametersPanel";
import { LensSettingsPanel } from "../panels/LensSettingsPanel";
import { MaskPanel } from "../panels/MaskPanel";
import { MetadataPanel } from "../panels/MetadataPanel";
import { OptimizerPanel } from "../panels/OptimizerPanel";
import { PreviewPanel } from "../panels/PreviewPanel";
import { ProjectAssistantPanel } from "../panels/ProjectAssistantPanel";
import { ProjectSettingsPanel } from "../panels/ProjectSettingsPanel";
import { SourceImagesPanel } from "../panels/SourceImagesPanel";
import { PT_PANELS } from "./panels";

const BatchBuilder = React.lazy(async () => ({
  default: (await import("../../components/batch/BatchBuilder")).BatchBuilder,
}));

type PanelHostProps = {
  tab: UiModeTabId;
  commandActions: CommandActions;
  helpLabel: (topic: string) => string;
  onOpenHelp: (helpId: string) => void;
};

/**
 * Panel host: mounts the panels under the static sidebar
 * items. E2 replaced the interim hosts of eight panels, E4 the PE/DV windows,
 * E5 the Control Points editor + Optimizer, E6 the Exposure/Create panels +
 * the Batch Stitcher surface. E7 moved Diagnostics + Batch Center into their
 * final hosts (Tools ▸ AuraStitch dialog; the Batch Stitcher surface) — no
 * top-level workspace remains for them.
 */
export function PanelHost(props: PanelHostProps) {
  const tr = useTr();
  const tab = props.tab;

  let label = tr("Project Assistant");
  let content: React.ReactNode = null;
  /** Fill panels claim the remaining height; scroll panels flow naturally. */
  let fill = false;

  switch (tab) {
    case "project_assistant":
      // The 3-step wizard (the old SetupWorkspace landing retired).
      content = <ProjectAssistantPanel commandActions={props.commandActions} />;
      break;
    case "source_images":
      label = tr("Source Images");
      // The Source Images table (filters/selection moved to the Images menu +
      // the table context menu).
      content = <SourceImagesPanel commandActions={props.commandActions} />;
      break;
    case "lens_settings":
      label = tr("Lens Settings");
      // Lens settings; calibration + lens-DB flow live in its
      // "AuraStitch extras" section.
      content = <LensSettingsPanel />;
      break;
    case "control_points":
      // The dual-pane editor (CP commands + on-demand residuals).
      label = tr("Control Points");
      content = <ControlPointsPanel />;
      fill = true;
      break;
    case "image_parameters":
      // The real Image Parameters table (poses + photometric columns).
      label = tr("Image Parameters");
      content = <ImageParametersPanel />;
      break;
    case "exposure":
      // Exposure panel: plots over `vignetting_get_preview` +
      // the response-curve commands, Optimize now!/Settings/Reset. The
      // advanced color/seam tools remain in the refine inspector interim
      // surface (the E3-era host dies in E7).
      label = tr("Exposure");
      content = <ExposurePanel />;
      break;
    case "preview":
      // Preview panel: the panel does not draw the render; the
      // Preview button opens the Panorama Editor window (live since E4).
      label = tr("Preview");
      content = <PreviewPanel />;
      break;
    case "create_panorama":
      // Create panel: format-audited dropdown, read-only
      // settings summary, output path, blended-vs-layers (layers disabled:
      // no IPC yet), "Save and send to Batch Stitcher", Advanced section.
      label = tr("Create Panorama");
      content = <CreatePanoramaPanel commandActions={props.commandActions} />;
      break;
    case "batch_builder":
      label = tr("Batch Builder");
      content = <BatchBuilder />;
      break;
    case "batch_stitcher":
      // The main-window content surface over the real queue
      // commands (browser-mock fakes them for e2e).
      label = tr("Batch Stitcher");
      content = <BatchStitcherSurface />;
      fill = true;
      break;
    case "crop":
      // Crop panel.
      label = tr("Crop");
      content = <CropPanel />;
      break;
    case "mask":
      // Mask panel: the mask brush in the main window
      // (strip + shared MaskCanvas machinery) with Fill, cross-image
      // copy/paste and mask-PNG load/save. The PE masking section stays.
      label = tr("Mask");
      content = <MaskPanel />;
      fill = true;
      break;
    case "optimizer":
      // Optimizer over `optimizer_run` (thin wrapper).
      label = tr("Optimizer");
      content = <OptimizerPanel />;
      break;
    case "project_settings":
      // Project settings + rig/stereo extras.
      label = tr("Project Settings");
      content = <ProjectSettingsPanel />;
      break;
    case "metadata":
      // Metadata panel.
      label = tr("Metadata");
      content = <MetadataPanel />;
      break;
    default: {
      label = tr(PT_PANELS.find((panel) => panel.id === tab)?.label ?? "Project Assistant");
      content = <PlaceholderPanel note="E7" />;
      break;
    }
  }

  return (
    // min-h-0 on the wrapper is what lets `.pt-panel-scroll` (flex:1 +
    // min-height:0 + overflow:auto) actually scroll: without it the flex
    // child's min-height:auto grows with the panel content and `.pt-main`
    // clips it instead (the tall Project Settings panel hit it).
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="pt-panel-header">
        <h1>{label}</h1>
      </div>
      <div className={fill ? "flex min-h-0 flex-1 flex-col" : "pt-panel-scroll"}>
        <React.Suspense fallback={null}>{content}</React.Suspense>
      </div>
    </div>
  );
}

/** Honest empty state for panels whose content is not available yet. */
export function PlaceholderPanel(props: { note: string }) {
  const tr = useTr();
  return (
    <div className="pt-panel-empty">{tr("This panel ships in {note}.", { note: props.note })}</div>
  );
}
