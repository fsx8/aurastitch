import React from "react";
import { useAppStore } from "../../app/store";
import type { PanobellaProjectV1 } from "../../app/types";
import type { CommandActions } from "../../commands/types";
import { useTr } from "../../i18n";
import { GridAssistantDialog } from "../dialogs/GridAssistantDialog";
import { RefreshIcon, ReloadFilesIcon } from "../icons";
import { togglePtWindow } from "../shell/windowsSlice";
import { PtButton } from "../widgets/PtButton";
import { fileNameOf, PtPreviewThumb } from "./PtPreviewThumb";

/**
 * Project Assistant: the landing panel in three steps — (1) the numbered
 * photo strip with refresh/reload and the links that add, sort or remove
 * photos, (2) lens and framing with the way into the Panorama Editor,
 * (3) "Create panorama…".
 *
 * The wizard replaces the old SetupWorkspace landing surface (E1 interim);
 * the assistant's recipes moved to Tools ▸ Panobella ▸ Recipes (dialog
 * polish in E7) and recovery lives in File ▸ Restore Recovery Point… (E1).
 */

const STRIP_LIMIT = 12;

/** Lens summary for step 2 ("Lens: 26 mm rectilinear"). */
export function lensSummary(project: PanobellaProjectV1): string {
  const focal =
    project.images.find((img) => img.exif?.focal_length_mm != null)?.exif?.focal_length_mm ?? null;
  if (focal != null) {
    return `${Math.round(focal * 100) / 100} mm rectilinear`;
  }
  const fx = project.lens_groups?.[0]?.params?.fx;
  if (fx != null && Number.isFinite(fx) && fx > 0) {
    return `${Math.round(fx)} mm (solved)`;
  }
  return "";
}

export function ProjectAssistantPanel(props: { commandActions?: CommandActions }) {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const project = projectState?.project ?? null;
  const setTab = useAppStore((store) => store.setTab);
  const setLayout = useAppStore((store) => store.setLayout);
  // Bumped by the strip's refresh button so the thumbnails re-fetch through
  // the preview seam (per-strip refresh).
  const [thumbEpoch, setThumbEpoch] = React.useState(0);
  const [gridAssistantOpen, setGridAssistantOpen] = React.useState(false);

  if (!project) {
    return <div className="pt-panel-empty">{tr("No project loaded.")}</div>;
  }

  const images = project.images;
  const hasImages = images.length > 0;

  const openPanoramaEditor = () => {
    setLayout((prev) => ({ ...prev, windows: togglePtWindow(prev.windows, "panorama_editor") }));
  };

  return (
    <div className="pt-assistant" data-testid="project-assistant-panel">
      <div className="pt-assistant-step">
        <div className="pt-assistant-step-badge">1</div>
        <h2 className="pt-assistant-step-title">{tr("Source images")}</h2>
      </div>
      {hasImages ? (
        <>
          <div className="pt-assistant-strip" role="list" key={thumbEpoch}>
            {images.slice(0, STRIP_LIMIT).map((image, index) => (
              <div key={image.id} className="pt-assistant-thumb" role="listitem">
                <PtPreviewThumb
                  imageId={image.id}
                  path={image.image.path}
                  maxDimension={96}
                  alt={fileNameOf(image.image.path)}
                  warped
                  warpStateKey={`${projectState?.project?.camera_solution ? "solved" : "unsolved"}:${projectState?.solution_stale ? "stale" : "fresh"}`}
                />
                <div className="pt-assistant-thumb-num">{index + 1}</div>
              </div>
            ))}
            {images.length > STRIP_LIMIT ? (
              <div className="pt-assistant-strip-more">+{images.length - STRIP_LIMIT}</div>
            ) : null}
          </div>
          <div className="pt-assistant-strip-actions">
            <PtButton
              ariaLabel={tr("Refresh thumbnails")}
              title={tr("Refresh thumbnails")}
              onClick={() => setThumbEpoch((epoch) => epoch + 1)}
            >
              <RefreshIcon size={14} />
            </PtButton>
            <PtButton
              ariaLabel={tr("Grid assistant…")}
              title={tr(
                "Plan a multi-row capture, inspect the detected capture grid and snap the aligned poses onto it (missing positions highlighted).",
              )}
              onClick={() => setGridAssistantOpen(true)}
            >
              {tr("Grid assistant…")}
            </PtButton>
            <PtButton
              ariaLabel={tr("Reload images from disk")}
              title={tr(
                "Re-read the source image files from disk (picks up re-shot or replaced photos; keeps all settings).",
              )}
              onClick={() => props.commandActions?.reload_images_from_disk()}
            >
              <ReloadFilesIcon size={14} />
            </PtButton>
            <button
              type="button"
              className="pt-link"
              onClick={() => {
                void props.commandActions?.images_add_dialog();
              }}
            >
              {tr("Add photos")}
            </button>
            <button type="button" className="pt-link" onClick={() => setTab("source_images")}>
              {tr("Sort or remove photos")}
            </button>
          </div>
        </>
      ) : (
        <div className="pt-assistant-strip-actions">
          <button
            type="button"
            className="pt-link"
            onClick={() => {
              void props.commandActions?.images_add_dialog();
            }}
          >
            {tr("Add your photos")}
          </button>
        </div>
      )}

      <div className="pt-assistant-step">
        <div className="pt-assistant-step-badge">2</div>
        <h2 className="pt-assistant-step-title">{tr("Lens and framing")}</h2>
      </div>
      <div className="pt-assistant-setup">
        <div className="pt-assistant-setup-row">
          <span className="pt-assistant-setup-label">{tr("Lens:")}</span>
          <button type="button" className="pt-link" onClick={() => setTab("lens_settings")}>
            {hasImages ? lensSummary(project) || tr("Lens Settings") : tr("Lens Settings")}
          </button>
          <span className="pt-assistant-setup-label">{tr("Camera:")}</span>
          <button type="button" className="pt-link" onClick={() => setTab("lens_settings")}>
            {tr("Camera")}
          </button>
        </div>
        <div className="pt-assistant-setup-row">
          <span>
            {tr("Check the stitch and adjust its framing in the")}{" "}
            <button
              type="button"
              className="pt-link"
              onClick={openPanoramaEditor}
              title={tr("Opens the Panorama Editor window.")}
            >
              {tr("Panorama Editor")}
            </button>
            .
          </span>
        </div>
      </div>

      <div className="pt-assistant-step">
        <div className="pt-assistant-step-badge">3</div>
        <div className="pt-assistant-create">
          <PtButton variant="primary" onClick={() => setTab("create_panorama")}>
            {tr("Create panorama…")}
          </PtButton>
        </div>
      </div>
      {gridAssistantOpen ? (
        <GridAssistantDialog onClose={() => setGridAssistantOpen(false)} />
      ) : null}
    </div>
  );
}
