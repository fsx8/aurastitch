import React from "react";
import { useTr } from "../../i18n";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { appInvoke } from "../../runtime";
import { getPreviewRenderStatus, subscribePreviewRenderStatus } from "../panoramaEditor/previewRenderStatus";
import { togglePtWindow } from "../shell/windowsSlice";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtNumberField } from "../widgets/PtNumberField";
import { fileNameOf } from "./PtPreviewThumb";

/**
 * Preview panel: "Width x height: N x N
 * pixels" + Preview button, and the "Include images" per-image checklist.
 *
 * The panel itself does not draw the render — the Panorama Editor window is
 * the live preview, so the Preview button opens that
 * window via the same target the `project.preview` menu command uses
 * (`windows.panorama_editor`).
 *
 * The W×H fields write the editor base size + crop rect through
 * `editor_set_output_size` — exactly the ADR-0004 framing state, nothing
 * render-path adjacent. The displayed values are the current
 * post-crop output size (`editor.output_size()`), like `job_start_snapshot`.
 * The include checkboxes map onto `project_set_image_enabled` (the
 * engine's enabled flag).
 */
export function PreviewPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setLayout = useAppStore((store) => store.setLayout);
  const project = projectState?.project ?? null;

  // Preview render feedback: the Panorama Editor's full-frame
  // render is a complete stitch at output size (minutes in debug builds).
  // While it runs, the Preview button disables and an inline status shows —
  // the same signal the editor window overlays on its canvas.
  const previewRenderStatus = React.useSyncExternalStore(
    subscribePreviewRenderStatus,
    getPreviewRenderStatus,
    getPreviewRenderStatus
  );
  const renderInFlight = previewRenderStatus.inFlight > 0;

  if (!project || project.images.length === 0) {
    return <div className="pt-panel-empty">{tr("No images: add source images first.")}</div>;
  }

  const editor = project.editor;
  const crop = editor.crop_rect ?? null;
  const outW = crop ? crop.width : editor.output_width;
  const outH = crop ? crop.height : editor.output_height;

  const commitSize = async (width: number, height: number) => {
    if (!Number.isFinite(width) || !Number.isFinite(height) || width < 1 || height < 1) return;
    try {
      const state = await appInvoke<ProjectStateResponse>("editor_set_output_size", {
        width: Math.round(width),
        height: Math.round(height),
        cropped: true,
      });
      applyProjectState(state);
    } catch {
      // Validation errors keep the previous size (the fields revert).
    }
  };

  const setIncluded = async (imageId: number, enabled: boolean) => {
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_image_enabled", {
        image_id: imageId,
        enabled,
      });
      applyProjectState(state);
    } catch {
      // Command errors keep the previous value.
    }
  };

  const openPanoramaEditor = () => {
    setLayout((prev) => ({ ...prev, windows: togglePtWindow(prev.windows, "panorama_editor") }));
  };

  return (
    <div className="pt-preview" data-testid="preview-panel">
      <div className="pt-preview-size-row">
        <span className="pt-preview-size-label">{tr("Width x height:")}</span>
        <PtNumberField
          value={outW}
          min={1}
          step={1}
          title={tr(
            "Preview output size — writes the panorama output size and crop rect (no render-path framing)."
          )}
          onCommit={(value) => void commitSize(value, outH)}
        />
        <span className="pt-preview-x">x</span>
        <PtNumberField
          value={outH}
          min={1}
          step={1}
          title={tr(
            "Preview output size — writes the panorama output size and crop rect (no render-path framing)."
          )}
          onCommit={(value) => void commitSize(outW, value)}
        />
        <span className="pt-preview-unit">{tr("pixels")}</span>
        <PtButton
          variant="primary"
          disabled={renderInFlight}
          onClick={openPanoramaEditor}
          title={tr(
            "Opens the Panorama Editor window."
          )}
        >
          {renderInFlight ? tr("Rendering…") : tr("Preview")}
        </PtButton>
      </div>

      {renderInFlight ? (
        <div className="pt-preview-status" data-testid="preview-render-status" role="status">
          <span className="pe-render-spinner" aria-hidden="true" />
          {tr("Rendering preview… (the Panorama Editor opens when it is ready)")}
        </div>
      ) : previewRenderStatus.lastError ? (
        <div
          className="pt-preview-status pt-preview-status-error"
          data-testid="preview-render-status-error"
          role="alert"
          title={previewRenderStatus.lastError}
        >
          {tr("Preview render failed: {error}", { error: previewRenderStatus.lastError })}
        </div>
      ) : null}

      <div className="pt-preview-include">
        <div className="pt-preview-include-label">{tr("Include images:")}</div>
        <div className="pt-preview-include-list" role="list">
          {project.images.map((image, index) => (
            <div key={image.id} className="pt-preview-include-row" role="listitem">
              <div className="pt-preview-include-num">{index + 1}</div>
              <PtCheckbox
                label={fileNameOf(image.image.path)}
                checked={image.enabled}
                onChange={(checked) => void setIncluded(image.id, checked)}
              />
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
