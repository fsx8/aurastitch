/**
 * Seam section in the PE sidebar (seam-editing E2/E3): the Seam tool's
 * controls — per-image ownership selector, brush radius, eraser, clear —
 * plus the guards for seam settings and the re-solve indicator.
 *
 * The guard evaluation lives in `./seam/seamTool.ts` (pure, unit-tested);
 * this component renders its verdicts and drives the IPC.
 */

import React from "react";
import type { ProjectImageV1, ProjectStateResponse } from "../../app/types";
import { k, useTr } from "../../i18n";
import { errorMessage } from "../../lib/errors";
import { pathBaseName } from "../../lib/paths";
import { appInvoke } from "../../runtime";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import {
  constraintCanvasIsStale,
  evaluateSeamToolGuard,
  type SeamToolBlock,
} from "./seam/seamTool";

export type PeSeamSectionProps = {
  projectState: ProjectStateResponse;
  images: ProjectImageV1[];
  /** Selected ownership target (image id). */
  targetImageId: number | null;
  setTargetImageId: (id: number | null) => void;
  brushRadius: number;
  setBrushRadius: (r: number) => void;
  eraser: boolean;
  setEraser: (v: boolean) => void;
  /** True while the post-stroke re-solve settle frame is in flight. */
  resolving: boolean;
  onApplyState: (state: ProjectStateResponse) => void;
  onError: (message: string) => void;
};

function blockHintKey(block: SeamToolBlock): string {
  switch (block.kind) {
    case "seam-off":
      return k(
        "Seam finding is off, so there is no seam to edit. Enable it to paint seam constraints.",
      );
    case "simple-mode":
      return k(
        "Seam constraints require the optimum seam mode (seam mode: graphcut). The simple finder ignores them.",
      );
    case "no-images":
      return k("No images to constrain yet.");
    case "no-canvas":
      return k("No output canvas yet.");
  }
}

export function PeSeamSection(props: PeSeamSectionProps) {
  const tr = useTr();
  const { projectState } = props;
  const photometric = projectState.project.photometric;
  const editor = projectState.project.editor;
  const constraints = projectState.project.seam_constraints ?? null;

  const guard = evaluateSeamToolGuard({
    seamSetting: photometric.seam,
    seamMode: photometric.seam_mode,
    imageCount: props.images.length,
    baseWidth: editor.output_width,
    baseHeight: editor.output_height,
  });
  const canvasStale = constraintCanvasIsStale(
    constraints,
    editor.output_width,
    editor.output_height,
  );

  // Buttons disable while their photometric invoke is in flight (a double
  // click must not stack two settings writes).
  const [busy, setBusy] = React.useState(false);

  // F7: enabling seam finding must produce a PAINTABLE seam in ONE step —
  // seam finding on AND the optimum (graph-cut) finder in the same update.
  // Setting only `seam: "on"` left `seam_mode: "simple"`, which swapped the
  // guard for the dead-end "constraints require the optimum seam mode"
  // banner and created the on+simple state the seam solver ignores
  // constraints under (the same inconsistent pair that poisons autosaves).
  // Mode ids match the Exposure ▸ Seam Placement dropdown ("Graph Cut
  // (Optimum)" = "graphcut") and the guard in ./seam/seamTool.ts.
  const applySeamSettings = async (updates: Partial<typeof photometric>) => {
    setBusy(true);
    try {
      const state = await appInvoke<ProjectStateResponse>("project_set_photometric", {
        settings: { ...photometric, ...updates },
      });
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    } finally {
      setBusy(false);
    }
  };
  const enableSeam = () => applySeamSettings({ seam: "on", seam_mode: "graphcut" });
  const switchToGraphCut = () => applySeamSettings({ seam_mode: "graphcut" });

  const clearConstraints = async () => {
    try {
      const state = await appInvoke<ProjectStateResponse>("seam_constraint_clear", {});
      props.onApplyState(state);
    } catch (error) {
      props.onError(errorMessage(error));
    }
  };

  return (
    <div data-testid="pe-seam-section">
      {!guard.paintingAllowed && guard.block ? (
        <div className="pe-disclosure" data-testid="pe-seam-guard" role="status">
          ⓘ {tr(blockHintKey(guard.block))}
          {guard.block.kind === "seam-off" ? (
            <div className="pe-field-row">
              <PtButton disabled={busy} onClick={() => void enableSeam()}>
                {tr("Enable seam finding")}
              </PtButton>
            </div>
          ) : null}
          {guard.block.kind === "simple-mode" ? (
            // F7: never a dead-end banner. The seam=on + simple state (whether
            // from an older autosave or the Exposure panel's Seam Placement
            // dropdown) blocks painting, so the guard carries its own fix.
            <div className="pe-field-row">
              <PtButton disabled={busy} onClick={() => void switchToGraphCut()}>
                {tr("Switch to graph cut")}
              </PtButton>
            </div>
          ) : null}
        </div>
      ) : null}

      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Paint ownership for:")}</span>
        <PtDropdown
          value={props.targetImageId === null ? "" : String(props.targetImageId)}
          disabled={!guard.paintingAllowed}
          options={props.images.map((image, index) => ({
            value: String(image.id),
            label: `${index + 1}. ${pathBaseName(image.image.path)}`,
          }))}
          onChange={(value) => props.setTargetImageId(Number(value))}
        />
      </div>
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Brush radius:")}</span>
        <PtNumberField
          value={props.brushRadius}
          min={0}
          max={512}
          step={1}
          disabled={!guard.paintingAllowed}
          title={tr("Brush radius in output-canvas pixels (0 = single pixel).")}
          onCommit={props.setBrushRadius}
        />
        <PtCheckbox
          label={tr("Eraser (paint free)")}
          checked={props.eraser}
          disabled={!guard.paintingAllowed}
          onChange={props.setEraser}
          title={tr("Eraser strokes remove pins; the solver is free there again.")}
        />
      </div>

      <div className="pe-field-row" data-testid="pe-seam-actions">
        <PtButton disabled={!constraints} onClick={() => void clearConstraints()}>
          {tr("Clear all constraints")}
        </PtButton>
        {props.resolving ? (
          <span className="pe-value" data-testid="pe-seam-resolving" role="status">
            {tr("Re-solving seam…")}
          </span>
        ) : null}
      </div>

      <div className="pe-disclosure">
        ⓘ{" "}
        {tr(
          "Paint on the canvas with the Seam tool: strokes pin output pixels to the selected image; the seam re-solves around them (one undo entry per stroke).",
        )}
      </div>
      {canvasStale && constraints ? (
        <div className="pe-disclosure" data-testid="pe-seam-canvas-stale">
          ⓘ{" "}
          {tr(
            "The canvas size changed since these constraints were painted ({authoredW}x{authoredH} vs {baseW}x{baseH}); strokes rescale proportionally.",
            {
              authoredW: constraints.canvas_width,
              authoredH: constraints.canvas_height,
              baseW: editor.output_width,
              baseH: editor.output_height,
            },
          )}
        </div>
      ) : null}
    </div>
  );
}
