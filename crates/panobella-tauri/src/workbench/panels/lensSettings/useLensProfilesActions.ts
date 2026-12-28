import type {
  CalibrationSolveResponse,
  LensGroupV1,
  LensProfileV1,
  ProjectStateResponse,
} from "../../../app/types";
import type { ConfirmDialogs, RequestSingleField } from "./actionsShared";
import type { TrFn } from "./types";
import { useLensProfileBindingActions } from "./useLensProfileBindingActions";
import { useLensProfileCalibrationActions } from "./useLensProfileCalibrationActions";
import { useLensProfileLibraryActions } from "./useLensProfileLibraryActions";

export function useLensProfilesActions(options: {
  tr: TrFn;
  dialogs: ConfirmDialogs;
  requestSingleField: RequestSingleField;
  onUpdateState: (state: ProjectStateResponse) => void;
  onError: (message: string | null) => void;
  profiles: LensProfileV1[];
  lensGroups: LensGroupV1[];
  availableLensGroupIds: string[];
  outOfSyncLensGroupIdList: string[];
  selectedProfile: LensProfileV1 | null;
  createFromLensGroupId: string;
  createFromLensGroupName: string;
  setCreateFromLensGroupError: (value: string | null) => void;
  setCreateFromLensGroupOpen: (value: boolean) => void;
  setSelectedId: (value: string | null) => void;
  calibLensGroupId: string;
  calibPreset: string;
  calibName: string;
  calibApplyAfterSave: boolean;
  calibResult: CalibrationSolveResponse | null;
  setCalibResult: (value: CalibrationSolveResponse | null) => void;
  setCalibJustApplied: (value: boolean) => void;
}) {
  const libraryActions = useLensProfileLibraryActions(options);
  const bindingActions = useLensProfileBindingActions(options);
  const calibrationActions = useLensProfileCalibrationActions(options);

  return {
    ...libraryActions,
    ...bindingActions,
    ...calibrationActions,
  };
}
