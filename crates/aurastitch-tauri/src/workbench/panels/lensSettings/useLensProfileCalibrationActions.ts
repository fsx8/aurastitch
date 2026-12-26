import { appInvoke } from "../../../app/runtime";
import React from "react";
import type {
  CalibrationSaveProfileResponse,
  CalibrationSolveResponse,
  ProjectStateResponse,
} from "../../../app/types";
import {
  errorMessage,
  type LensProfilesActionBase,
} from "./actionsShared";

type UseLensProfileCalibrationActionsOptions = LensProfilesActionBase & {
  calibLensGroupId: string;
  calibPreset: string;
  calibName: string;
  calibApplyAfterSave: boolean;
  calibResult: CalibrationSolveResponse | null;
  setCalibResult: (value: CalibrationSolveResponse | null) => void;
  setSelectedId: (value: string | null) => void;
  setCalibJustApplied: (value: boolean) => void;
};

export function useLensProfileCalibrationActions(options: UseLensProfileCalibrationActionsOptions) {
  const handleSolveCalibration = React.useCallback(async () => {
    if (!options.calibLensGroupId) return;

    options.onError(null);
    options.setCalibJustApplied(false);
    try {
      options.setCalibResult(
        await appInvoke<CalibrationSolveResponse>("calibration_solve_lens_group", {
          lens_group_id: options.calibLensGroupId,
          preset: options.calibPreset,
        })
      );
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleSaveCalibrationProfile = React.useCallback(async () => {
    const name = options.calibName.trim();
    if (!name || !options.calibResult?.profile_preview) return;

    options.onError(null);
    try {
      const response = await appInvoke<CalibrationSaveProfileResponse>("calibration_save_profile", {
        lens_group_id: options.calibLensGroupId,
        name,
        profile_preview: options.calibResult.profile_preview,
        apply_after_save: options.calibApplyAfterSave,
      });
      options.onUpdateState(response.state);
      options.setSelectedId(response.profile_id);
      options.setCalibJustApplied(!!options.calibApplyAfterSave);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  const handleRollbackCalibration = React.useCallback(async () => {
    options.onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_undo");
      options.onUpdateState(nextState);
      options.setCalibJustApplied(false);
    } catch (error: unknown) {
      options.onError(errorMessage(error));
    }
  }, [options]);

  return {
    handleSolveCalibration,
    handleSaveCalibrationProfile,
    handleRollbackCalibration,
  };
}
