import React from "react";
import { useAppStore } from "../../../app/store";
import type {
  PanobellaProjectV1,
  CalibrationSolveResponse,
  LensGroupV1,
  LensProfilesStatusResponse,
  LensProfileV1,
  ProjectImageV1,
} from "../../../app/types";
import { useDialogs } from "../../../components/dialogs/useDialogs";
import { useTr } from "../../../i18n";
import { appInvoke } from "../../../runtime";
import { useLensDbFlow } from "../sourceImages/hooks/useLensDbFlow";
import { useLensProfilesActions } from "./useLensProfilesActions";
import { buildLensProfilesViewState } from "./viewState";

export function referenceImageOf(
  project: PanobellaProjectV1,
  groupId: string | null,
): ProjectImageV1 | null {
  return (
    (groupId ? project.images.find((img) => img.lens_group_id === groupId) : undefined) ??
    project.images[0] ??
    null
  );
}

/** Reference-image source dimensions for the derived shift displays. */
export function useReferenceImageSize(
  path: string | null,
): { width: number; height: number } | null {
  const [size, setSize] = React.useState<{ width: number; height: number } | null>(null);
  React.useEffect(() => {
    let canceled = false;
    if (!path) {
      setSize(null);
      return undefined;
    }
    appInvoke<{ width: number; height: number }>("image_dimensions", { path })
      .then((result) => {
        if (!canceled) setSize(result);
      })
      .catch(() => {
        if (!canceled) setSize(null);
      });
    return () => {
      canceled = true;
    };
  }, [path]);
  return size;
}

/** Profiles, calibration and the lens database for one lens group; the first
 * one unless `groupId` names another. */
export function useLensTools(args: {
  project: PanobellaProjectV1 | null;
  groupId?: string | null;
  selectedProfileId: string | null;
  onSelectProfile: (id: string | null) => void;
}) {
  const tr = useTr();
  const dialogs = useDialogs();
  const { project, selectedProfileId } = args;
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);

  const [status, setStatus] = React.useState<LensProfilesStatusResponse | null>(null);
  const [createFromGroupOpen, setCreateFromGroupOpen] = React.useState(false);
  const [createFromLensGroupId, setCreateFromLensGroupId] = React.useState("");
  const [createFromLensGroupName, setCreateFromLensGroupName] = React.useState("");
  const [createFromLensGroupError, setCreateFromLensGroupError] = React.useState<string | null>(
    null,
  );
  const [explainImageId, setExplainImageId] = React.useState<number | null>(null);
  const lensGroups: LensGroupV1[] = React.useMemo(
    () => project?.lens_groups ?? [],
    [project?.lens_groups],
  );
  const referenceGroupId = args.groupId ?? project?.lens_groups?.[0]?.id ?? null;
  const referenceImage = project ? referenceImageOf(project, referenceGroupId) : null;
  const referencePath = referenceImage?.image.path ?? null;
  // Calibration + bindings ("Panobella extras") state — mirrors
  // LensProfilesTab; the flows reuse the same hooks and IPC unchanged.
  const [calibLensGroupId, setCalibLensGroupId] = React.useState("");
  const [calibPreset, setCalibPreset] = React.useState("accurate");
  const [calibName, setCalibName] = React.useState("Calibrated profile");
  const [calibApplyAfterSave, setCalibApplyAfterSave] = React.useState(true);
  const [calibResult, setCalibResult] = React.useState<CalibrationSolveResponse | null>(null);
  const [calibJustApplied, setCalibJustApplied] = React.useState(false);

  const viewState = React.useMemo(
    () =>
      buildLensProfilesViewState({
        project: (project ?? {
          images: [],
          lens_groups: [],
          lens_profiles: [],
          lens_profile_bindings: {},
        }) as PanobellaProjectV1,
        status,
        filter: "",
        selectedId: selectedProfileId,
      }),
    [project, selectedProfileId, status],
  );
  const {
    profiles: viewProfiles,
    lensGroups: viewLensGroups,
    bindings,
    sortedProfiles,
    selectedProfile,
    statusByLensGroupIdMap,
    outOfSyncLensGroupIdList,
    availableLensGroupIds,
  } = viewState;
  const requestSingleField = React.useCallback(
    async (opts: { title: string; label: string; initialValue?: string; confirmText?: string }) => {
      const values = await dialogs.form({
        title: opts.title,
        confirmText: opts.confirmText,
        fields: [
          { id: "value", label: opts.label, type: "text", initialValue: opts.initialValue ?? "" },
        ],
      });
      return values ? (values.value ?? "") : null;
    },
    [dialogs],
  );
  const actions = useLensProfilesActions({
    tr,
    dialogs,
    requestSingleField,
    onUpdateState: applyProjectState,
    onError: setError,
    profiles: viewProfiles as LensProfileV1[],
    lensGroups: viewLensGroups,
    availableLensGroupIds,
    outOfSyncLensGroupIdList,
    selectedProfile: (selectedProfile as LensProfileV1 | null) ?? null,
    createFromLensGroupId,
    createFromLensGroupName,
    setCreateFromLensGroupError,
    setCreateFromLensGroupOpen: setCreateFromGroupOpen,
    setSelectedId: args.onSelectProfile,
    calibLensGroupId,
    calibPreset,
    calibName,
    calibApplyAfterSave,
    calibResult,
    setCalibResult,
    setCalibJustApplied,
  });

  React.useEffect(() => {
    appInvoke<LensProfilesStatusResponse>("lens_profiles_get_status")
      .then(setStatus)
      .catch(() => setStatus(null));
  }, [project?.lens_profiles, project?.lens_profile_bindings]);

  React.useEffect(() => {
    if (!calibLensGroupId && viewLensGroups.length > 0) {
      setCalibLensGroupId(String(viewLensGroups[0]?.id ?? ""));
    }
  }, [calibLensGroupId, viewLensGroups]);

  React.useEffect(() => {
    if (!createFromGroupOpen) return;
    const lensGroupId = String(viewLensGroups[0]?.id ?? "");
    setCreateFromLensGroupId(lensGroupId);
    setCreateFromLensGroupName(lensGroupId ? `Profile ${lensGroupId}` : "New profile");
    setCreateFromLensGroupError(null);
  }, [createFromGroupOpen, viewLensGroups]);

  // Per-group lens-DB flow (auto-match / review / save) for the reference group.
  const lensDbDecision = referenceGroupId
    ? (project?.lens_db_decisions?.[referenceGroupId] ?? null)
    : null;
  const lensDbFlow = useLensDbFlow({
    tr,
    dialogs,
    selectedLensGroupId: referenceGroupId,
    singleImage: referenceImage,
    lensDbDecision,
    onError: setError,
    onUpdateState: applyProjectState,
  });

  return {
    ...actions,
    status,
    lensGroups,
    referenceGroupId,
    referenceImage,
    referencePath,
    createFromGroupOpen,
    setCreateFromGroupOpen,
    createFromLensGroupId,
    setCreateFromLensGroupId,
    createFromLensGroupName,
    setCreateFromLensGroupName,
    createFromLensGroupError,
    explainImageId,
    setExplainImageId,
    calibLensGroupId,
    setCalibLensGroupId,
    calibPreset,
    setCalibPreset,
    calibName,
    setCalibName,
    calibApplyAfterSave,
    setCalibApplyAfterSave,
    calibResult,
    setCalibResult,
    calibJustApplied,
    setCalibJustApplied,
    viewLensGroups,
    bindings,
    sortedProfiles,
    selectedProfile,
    statusByLensGroupIdMap,
    outOfSyncLensGroupIdList,
    lensDbDecision,
    lensDbFlow,
  };
}

export type LensTools = ReturnType<typeof useLensTools>;
