/** The commands behind the gestures on the panorama. Every call is one undo
 * step; a failure goes to the shared error line. Used by the Panorama Editor
 * and the Picture window. */

import React from "react";
import { useAppStore, useAppStoreApi } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { rememberUndoGroup } from "../../app/undoGroups";
import { errorMessage } from "../../lib/errors";
import { appInvoke } from "../../runtime";
import type { CropRect } from "../renderer/PeEngine";
import { seamStrokePayload, type SeamStroke } from "./seam/seamTool";

export type EditorOverlayKey = "grid_enabled" | "horizon_enabled";

export type EditorCommits = {
  /** Runs one command that answers with the new project state. */
  run: (command: string, args?: Record<string, unknown>) => Promise<ProjectStateResponse | null>;
  /** Runs several commands as one undo step. After a failure the finished ones
   * are taken back. `since`: the steps after these counts belong to it too. */
  batch: (
    commands: Array<[command: string, args?: Record<string, unknown>]>,
    since?: { undo_len: number; redo_len: number },
  ) => Promise<ProjectStateResponse | null>;
  pose: (imageId: number, yawDeg: number, pitchDeg: number, rollDeg: number) => Promise<void>;
  rotation: (yawDeg: number, pitchDeg: number, rollDeg: number) => Promise<void>;
  /** `null` takes the crop away. */
  crop: (rect: CropRect | null) => Promise<void>;
  rectHfov: (hfovDeg: number) => Promise<void>;
  /** True when the stroke is in the project. */
  seamStroke: (stroke: SeamStroke) => Promise<boolean>;
  overlay: (key: EditorOverlayKey, value: boolean) => Promise<void>;
  previewMode: () => Promise<void>;
};

export function useEditorCommits(): EditorCommits {
  const store = useAppStoreApi();
  const applyProjectState = useAppStore((state) => state.applyProjectState);
  const setError = useAppStore((state) => state.setError);

  return React.useMemo(() => {
    const run: EditorCommits["run"] = async (command, args) => {
      try {
        const state = await appInvoke<ProjectStateResponse>(command, args);
        applyProjectState(state);
        return state;
      } catch (error) {
        setError(errorMessage(error));
        return null;
      }
    };
    const batch: EditorCommits["batch"] = async (commands, since) => {
      const before = store.getState().projectState?.undo;
      let state: ProjectStateResponse | null = null;
      try {
        for (const [command, args] of commands) {
          state = await appInvoke<ProjectStateResponse>(command, args);
        }
        if (before && state?.undo) rememberUndoGroup(since ?? before, state.undo);
      } catch (error) {
        setError(errorMessage(error));
        const start = before?.undo_len ?? 0;
        while (state && (state.undo?.undo_len ?? 0) > start) {
          const taken = await appInvoke<ProjectStateResponse>("project_undo").catch(() => null);
          if (!taken || (taken.undo?.undo_len ?? 0) >= (state.undo?.undo_len ?? 0)) break;
          state = taken;
        }
        if (state) applyProjectState(state);
        return null;
      }
      if (state) applyProjectState(state);
      return state;
    };
    const project = () => store.getState().projectState;
    return {
      run,
      batch,
      pose: async (imageId, yawDeg, pitchDeg, rollDeg) => {
        await run("project_set_image_pose", {
          image_id: imageId,
          yaw_deg: yawDeg,
          pitch_deg: pitchDeg,
          roll_deg: rollDeg,
        });
      },
      rotation: async (yawDeg, pitchDeg, rollDeg) => {
        await run("editor_set_rotation", {
          yaw_deg: yawDeg,
          pitch_deg: pitchDeg,
          roll_deg: rollDeg,
        });
      },
      crop: async (rect) => {
        if (!rect) {
          await run("editor_reset_crop");
          return;
        }
        const { x, y, width, height } = rect;
        await run("editor_set_crop_rect", { x, y, width, height });
      },
      rectHfov: async (hfovDeg) => {
        await run("editor_set_rectilinear_hfov", { hfov_deg: hfovDeg });
      },
      seamStroke: async (stroke) => {
        const editor = project()?.project.editor;
        if (!editor) {
          // Without a project the size of the canvas is unknown.
          setError("No project is open; the seam stroke was discarded.");
          return false;
        }
        const state = await run(
          "seam_constraint_apply_stroke",
          seamStrokePayload(stroke, editor.output_width, editor.output_height),
        );
        return state !== null;
      },
      overlay: async (key, value) => {
        const overlays = project()?.project.editor_ui.overlays;
        if (!overlays) return;
        await run("editor_set_overlays", {
          grid_enabled: overlays.grid_enabled,
          grid_density: overlays.grid_density,
          horizon_enabled: overlays.horizon_enabled,
          seam_overlay_enabled: overlays.seam_overlay_enabled,
          seam_overlay_mode: overlays.seam_overlay_mode,
          mask_overlay_enabled: overlays.mask_overlay_enabled,
          exposure_overlay_enabled: overlays.exposure_overlay_enabled,
          exposure_overlay_mode: overlays.exposure_overlay_mode,
          ghost_overlay_enabled: overlays.ghost_overlay_enabled,
          cost_overlay_enabled: overlays.cost_overlay_enabled,
          parallax_overlay_enabled: overlays.parallax_overlay_enabled ?? false,
          parallax_overlay_mode: overlays.parallax_overlay_mode ?? "axis",
          [key]: value,
        });
      },
      previewMode: async () => {
        await run("editor_set_post_process_preview_mode", {
          preview_mode:
            project()?.editor_preview_mode === "true_hdr" ? "display_referred" : "true_hdr",
        });
      },
    };
  }, [store, applyProjectState, setError]);
}
