import React from "react";
import { useTr } from "../../i18n";
import { useAppStore } from "../../app/store";
import { appInvoke } from "../../runtime";
import { useDialogs } from "../../components/dialogs/useDialogs";
import type { AuraProjectV1, ProjectStateResponse } from "../../app/types";
import type {
  CalibrationSolveResponse,
  LensGroupV1,
  LensProfilesStatusResponse,
  ProjectImageV1,
} from "../../app/types";
import { CreateFromLensGroupModal } from "./lensSettings/CreateFromLensGroupModal";
import { LensProfilesBindingsSection } from "./lensSettings/LensProfilesBindingsSection";
import { LensProfilesCalibrationSection } from "./lensSettings/LensProfilesCalibrationSection";
import { lensProfileSourceLabel } from "./lensSettings/lensProfilesUtils";
import { useLensProfilesActions } from "./lensSettings/useLensProfilesActions";
import { buildLensProfilesViewState } from "./lensSettings/viewState";
import type { LensProfileV1 } from "../../app/types";
import { useLensDbFlow } from "./sourceImages/hooks/useLensDbFlow";
import { LensDbReviewModal } from "./sourceImages/LensDbReviewModal";
import { LensDbSaveModal, LensDbSaveAuditNotice } from "./sourceImages/LensDbSaveModal";
import { MetadataExplainModal } from "./sourceImages/MetadataExplainModal";
import {
  fmtMetaNumber,
  metadataDisplayValue,
  metadataRawValue,
  metadataSourceLabel,
  overridePromptValue,
} from "./sourceImages/metadataHelpers";
import { LandscapeIcon, PortraitIcon, TrashIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDisclosure } from "../widgets/PtDisclosure";
import { PtDropdown } from "../widgets/PtDropdown";

/**
 * Lens Settings panel: the "Lens profile:" list
 * ("Global lens profile" + the project's profiles) and the rule-separated
 * Lens / Lens correction / Camera / EXIF sections, the individual-parameters
 * grid and the portrait-orientation toggles.
 *
 * Field coverage follows the engine: the
 * solved/EXIF-backed values render read-only (no manual
 * lens-param edit IPC exists — values change through Align/Optimize,
 * calibration, lens-DB matches and profile applies); Shear, "Mirror
 * horizontally", the individual-parameters grid and the portrait toggles
 * have no engine counterpart and ship disabled with tooltips.
 * "Lens database ▾" opens the Lens Database dialog.
 *
 * The bottom "AuraStitch extras" section hosts the AuraStitch-specific lens
 * flows (§3.1): the per-group lens-DB match/save flow and the calibration
 * assistant, reusing the existing hooks/components unchanged.
 */

const SENSOR_DIAG_35MM = 43.27;

type SourceValues = {
  focalMm: number | null;
  k1: number | null;
  k2: number | null;
  k3: number | null;
  cx: number | null;
  cy: number | null;
  sensorWidthMm: number | null;
  sensorHeightMm: number | null;
};

function referenceImageOf(project: AuraProjectV1, groupId: string | null): ProjectImageV1 | null {
  return (
    (groupId ? project.images.find((img) => img.lens_group_id === groupId) : undefined) ??
    project.images[0] ??
    null
  );
}

function groupValues(project: AuraProjectV1, groupId: string | null): SourceValues {
  const group =
    (groupId ? project.lens_groups.find((g) => g.id === groupId) : undefined) ??
    project.lens_groups[0];
  const exif = referenceImageOf(project, groupId)?.exif ?? null;
  return {
    focalMm: exif?.focal_length_mm ?? null,
    k1: group?.params?.k1 ?? null,
    k2: group?.params?.k2 ?? null,
    k3: group?.params?.k3 ?? null,
    cx: group?.params?.cx ?? null,
    cy: group?.params?.cy ?? null,
    sensorWidthMm: exif?.sensor_width_mm ?? null,
    sensorHeightMm: exif?.sensor_height_mm ?? null,
  };
}

function profileValues(project: AuraProjectV1, profileId: string): SourceValues | null {
  const profile = project.lens_profiles?.find((p) => p.id === profileId);
  if (!profile) return null;
  return {
    focalMm: null,
    k1: profile.params?.k1 ?? null,
    k2: profile.params?.k2 ?? null,
    k3: profile.params?.k3 ?? null,
    cx: profile.params?.cx ?? null,
    cy: profile.params?.cy ?? null,
    sensorWidthMm: null,
    sensorHeightMm: null,
  };
}

/** Reference-image source dimensions for the derived shift displays. */
function useReferenceImageSize(path: string | null): { width: number; height: number } | null {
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

function fmtNum(value: number | null | undefined, digits = 3): string {
  if (value == null || !Number.isFinite(value)) return "";
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: digits }).format(value);
}

export function LensSettingsPanel() {
  const tr = useTr();
  const dialogs = useDialogs();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const setLensDatabaseOpen = useAppStore((store) => store.setLensDatabaseOpen);
  const setCameraDatabaseOpen = useAppStore((store) => store.setCameraDatabaseOpen);
  const project = projectState?.project ?? null;

  const [selectedProfileId, setSelectedProfileId] = React.useState<string | null>(null);
  const [status, setStatus] = React.useState<LensProfilesStatusResponse | null>(null);
  const [createFromGroupOpen, setCreateFromGroupOpen] = React.useState(false);
  const [createFromLensGroupId, setCreateFromLensGroupId] = React.useState("");
  const [createFromLensGroupName, setCreateFromLensGroupName] = React.useState("");
  const [createFromLensGroupError, setCreateFromLensGroupError] = React.useState<string | null>(null);
  const [explainImageId, setExplainImageId] = React.useState<number | null>(null);
  const [extrasOpen, setExtrasOpen] = React.useState(true);

  const lensGroups: LensGroupV1[] = React.useMemo(
    () => project?.lens_groups ?? [],
    [project?.lens_groups]
  );
  const referenceGroupId = project?.lens_groups?.[0]?.id ?? null;
  const referenceImage = project ? referenceImageOf(project, referenceGroupId) : null;
  const referencePath = referenceImage?.image.path ?? null;
  const size = useReferenceImageSize(referencePath);

  // Calibration + bindings ("AuraStitch extras") state — mirrors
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
        }) as AuraProjectV1,
        status,
        filter: "",
        selectedId: selectedProfileId,
      }),
    [project, selectedProfileId, status]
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
  const sourceLabel = React.useCallback(
    (source?: string | null) => lensProfileSourceLabel(tr, source),
    [tr]
  );
  const requestSingleField = React.useCallback(
    async (opts: { title: string; label: string; initialValue?: string; confirmText?: string }) => {
      const values = await dialogs.form({
        title: opts.title,
        confirmText: opts.confirmText,
        fields: [
          { id: "value", label: opts.label, type: "text", initialValue: opts.initialValue ?? "" },
        ],
      });
      return values ? values.value ?? "" : null;
    },
    [dialogs]
  );
  const {
    handleCreateFromLensGroup,
    handleRemoveSelected,
    handleRenameSelected,
    handleApplySelectedToAll,
    handleReapplyOutOfSync,
    handleApplyProfileToLensGroup,
    handleReapplyLensGroupBinding,
    handleToggleLensGroupLock,
    handleSolveCalibration,
    handleSaveCalibrationProfile,
    handleRollbackCalibration,
  } = useLensProfilesActions({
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
    setSelectedId: setSelectedProfileId,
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
    ? project?.lens_db_decisions?.[referenceGroupId] ?? null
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

  if (!project) {
    return <div className="pt-panel-empty">{tr("No project loaded.")}</div>;
  }

  const profiles = project.lens_profiles ?? [];
  const globalValues = groupValues(project, referenceGroupId);
  const values =
    (selectedProfileId ? profileValues(project, selectedProfileId) : null) ?? globalValues;

  const sensorDiag =
    values.sensorWidthMm != null && values.sensorHeightMm != null
      ? Math.hypot(values.sensorWidthMm, values.sensorHeightMm)
      : null;
  const crop = sensorDiag != null && sensorDiag > 0 ? SENSOR_DIAG_35MM / sensorDiag : null;
  const hfov =
    values.focalMm != null && values.sensorWidthMm != null && values.sensorWidthMm > 0
      ? (2 * Math.atan(values.sensorWidthMm / (2 * values.focalMm)) * 180) / Math.PI
      : null;
  const shiftLong =
    values.cx != null && size && size.width > 1
      ? ((values.cx - (size.width - 1) / 2) / size.width) * 100
      : null;
  const shiftShort =
    values.cy != null && size && size.height > 1
      ? ((values.cy - (size.height - 1) / 2) / size.height) * 100
      : null;

  const unbackedTooltip = tr(
    "Not available yet — the control is disabled rather than showing fake values."
  );
  const readOnlyTooltip = tr(
    "Solved/EXIF value — changes through Align, Optimize, calibration, or lens-DB matches."
  );

  const applySelectedProfile = async () => {
    if (!selectedProfileId || !referenceGroupId) return;
    try {
      const state = await appInvoke<ProjectStateResponse>(
        "project_lens_profile_apply_to_lens_group",
        {
          lens_group_id: referenceGroupId,
          profile_id: selectedProfileId,
          locked: false,
          intrinsics: true,
          locks_priors: true,
          photometric: true,
        }
      );
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  const exif = referenceImage?.exif ?? null;
  const exifSummary = exif
    ? `${exif.lens_model ?? ""} @${fmtNum(exif.focal_length_mm, 2)}mm on ${exif.make_name ?? ""} ${
        exif.model_name ?? ""
      }`.trim()
    : tr("(no EXIF data)");

  // Input lens model: the dropdown reflects the
  // group's kind — seeded by factory lens-DB matches ("factory-recognized
  // default") and editable here. `params.fisheye.format` distinguishes the
  // circular (inscribed circle) and full-frame (sensor diagonal) variants.
  const referenceGroup =
    project.lens_groups.find((g) => g.id === referenceGroupId) ?? project.lens_groups[0] ?? null;
  const lensTypeValue =
    referenceGroup?.kind === "FisheyeEquidistant"
      ? referenceGroup.params?.fisheye?.format === "Fullframe"
        ? "fullframe-fisheye"
        : "circular-fisheye"
      : "rectilinear";

  const setLensType = async (value: string) => {
    if (!referenceGroupId) return;
    const currentFov = referenceGroup?.params?.fisheye?.fov_deg;
    try {
      const state = await appInvoke<ProjectStateResponse>("project_lens_group_set_model", {
        lens_group_id: referenceGroupId,
        model: value === "rectilinear" ? "pinhole-radtan" : "fisheye-equidistant",
        circle_format: value === "fullframe-fisheye" ? "fullframe" : "circular",
        fov_deg:
          value === "rectilinear" ||
          typeof currentFov !== "number" ||
          !Number.isFinite(currentFov) ||
          currentFov <= 1.0 ||
          currentFov >= 359.0
            ? 180.0
            : currentFov,
      });
      applyProjectState(state);
    } catch (error) {
      setError(String(error));
    }
  };

  return (
    <div className="pt-lens" data-testid="lens-settings-panel">
      <div className="pt-lens-grid">
        <div className="pt-lens-profiles">
          <div className="pt-field-label">{tr("Lens profile:")}</div>
          <div className="pt-lens-profile-list" role="listbox" aria-label={tr("Lens profile")}>
            <button
              type="button"
              role="option"
              aria-selected={selectedProfileId === null}
              className={
                selectedProfileId === null ? "pt-lensdb-row pt-lensdb-row-selected" : "pt-lensdb-row"
              }
              onClick={() => setSelectedProfileId(null)}
              title={tr("The lens-group defaults used when no profile is applied.")}
            >
              {tr("Global lens profile")}
            </button>
            {profiles.map((profile) => {
              const bindingStatus = status?.lens_groups?.find(
                (g) => g.binding?.profile_id === profile.id
              )?.status;
              return (
                <button
                  key={profile.id}
                  type="button"
                  role="option"
                  aria-selected={selectedProfileId === profile.id}
                  className={
                    selectedProfileId === profile.id
                      ? "pt-lensdb-row pt-lensdb-row-selected"
                      : "pt-lensdb-row"
                  }
                  onClick={() => setSelectedProfileId(profile.id)}
                  title={
                    bindingStatus
                      ? tr("Binding status: {status}", { status: bindingStatus })
                      : (profile.name ?? profile.id)
                  }
                >
                  {profile.name ?? profile.id}
                </button>
              );
            })}
          </div>
          <div className="pt-lens-profile-actions">
            <PtButton
              ariaLabel={tr("Add lens profile")}
              title={tr("New lens profile from lens group")}
              onClick={() => setCreateFromGroupOpen(true)}
            >
              +
            </PtButton>
            {/* Rename rides the shared prompt flow for the selected profile. */}
            {selectedProfileId ? (
              <PtButton
                title={tr("Rename the selected lens profile.")}
                onClick={() => {
                  void handleRenameSelected();
                }}
              >
                {tr("Rename")}
              </PtButton>
            ) : null}
            <PtButton
              ariaLabel={tr("Remove selected lens profile")}
              title={
                selectedProfileId
                  ? tr("Remove the selected lens profile from the project.")
                  : tr("Select a profile to remove it.")
              }
              disabled={!selectedProfileId}
              onClick={() => {
                void handleRemoveSelected();
              }}
            >
              <TrashIcon size={14} />
            </PtButton>
            {selectedProfileId ? (
              <PtButton
                title={tr("Apply this profile's values to the first lens group.")}
                onClick={() => void applySelectedProfile()}
              >
                {tr("Apply")}
              </PtButton>
            ) : null}
          </div>
        </div>

        <div className="pt-lens-sections">
          <div className="pt-section-header">
            <h2>{tr("Lens")}</h2>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Type:")}</span>
            <PtDropdown
              value={lensTypeValue}
              options={[
                { value: "rectilinear", label: tr("Rectilinear") },
                { value: "circular-fisheye", label: tr("Circular fisheye") },
                { value: "fullframe-fisheye", label: tr("Full-frame fisheye") },
              ]}
              onChange={(value) => {
                void setLensType(value);
              }}
              title={tr(
                "Input lens projection: Rectilinear (pinhole + radial distortion), Circular fisheye, or Full-frame fisheye (equidistant). A lens-database match seeds the default; switching resets the distortion coefficients."
              )}
              ariaLabel={tr("Lens type")}
            />
            <PtButton onClick={() => setLensDatabaseOpen(true)} title={tr("Open the Lens Database")}>
              {tr("Lens database")} ▾
            </PtButton>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Focal length:")}</span>
            <input
              className="pt-input pt-lens-field"
              value={values.focalMm != null ? `${fmtNum(values.focalMm, 2)} mm` : ""}
              readOnly
              disabled
              title={readOnlyTooltip}
              aria-label={tr("Focal length")}
            />
            <span className="pt-lens-label">{tr("theoretical:")}</span>
            <input
              className="pt-input pt-lens-field"
              value=""
              readOnly
              disabled
              title={readOnlyTooltip}
              aria-label={tr("theoretical focal length")}
            />
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Horizontal field of view:")}</span>
            <input
              className="pt-input pt-lens-field"
              value={hfov != null ? `${fmtNum(hfov, 2)} °` : ""}
              readOnly
              disabled
              title={readOnlyTooltip}
              aria-label={tr("Horizontal field of view")}
            />
          </div>

          <div className="pt-section-header">
            <h2>{tr("Lens correction")}</h2>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Distortion (a / b / c):")}</span>
            {(["k1", "k2", "k3"] as const).map((key) => (
              <input
                key={key}
                className="pt-input pt-lens-field"
                value={fmtNum(values[key])}
                readOnly
                disabled
                title={readOnlyTooltip}
                aria-label={tr("Distortion {channel}", { channel: key })}
              />
            ))}
            <PtButton disabled title={unbackedTooltip}>
              {tr("Reset")}
            </PtButton>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Shift (long / short side):")}</span>
            <input
              className="pt-input pt-lens-field"
              value={shiftLong != null ? `${fmtNum(shiftLong, 2)} %` : ""}
              readOnly
              disabled
              title={readOnlyTooltip}
              aria-label={tr("Shift long side")}
            />
            <input
              className="pt-input pt-lens-field"
              value={shiftShort != null ? `${fmtNum(shiftShort, 2)} %` : ""}
              readOnly
              disabled
              title={readOnlyTooltip}
              aria-label={tr("Shift short side")}
            />
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Shear (horz / vert):")}</span>
            <input
              className="pt-input pt-lens-field"
              value="0 px"
              readOnly
              disabled
              title={unbackedTooltip}
              aria-label={tr("Shear horizontal")}
            />
            <input
              className="pt-input pt-lens-field"
              value="0 px"
              readOnly
              disabled
              title={unbackedTooltip}
              aria-label={tr("Shear vertical")}
            />
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label" />
            <PtCheckbox
              label={tr("Mirror horizontally")}
              checked={false}
              disabled
              onChange={() => {}}
              title={unbackedTooltip}
            />
          </div>

          <div className="pt-section-header">
            <h2>{tr("Camera")}</h2>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-label">{tr("Sensor diagonal:")}</span>
            <input
              className="pt-input pt-lens-field"
              value={sensorDiag != null ? `${fmtNum(sensorDiag, 2)} mm` : ""}
              readOnly
              disabled
              title={tr(
                "From the source EXIF — edit through the camera metadata override (Source Images) or the camera database."
              )}
              aria-label={tr("Sensor diagonal")}
            />
            <span className="pt-lens-label">{tr("crop:")}</span>
            <input
              className="pt-input pt-lens-field"
              value={crop != null ? `${fmtNum(crop, 2)} x` : ""}
              readOnly
              disabled
              title={tr("Crop factor relative to a 35 mm full-frame sensor.")}
              aria-label={tr("crop factor")}
            />
            {/* The Camera Database dialog over the versioned
                camera-sensor store (camera_db_list/add/remove). */}
            <PtButton
              title={tr("Open the Camera Database (make/model + sensor diagonal entries).")}
              onClick={() => setCameraDatabaseOpen(true)}
            >
              {tr("Camera database")} ▾
            </PtButton>
          </div>

          <div className="pt-section-header">
            <h2>{tr("EXIF")}</h2>
          </div>
          <div className="pt-lens-row">
            <span className="pt-lens-exif" title={exifSummary}>
              {exifSummary}
            </span>
            <PtButton
              disabled={!referenceImage}
              title={tr("Show the source EXIF details")}
              onClick={() => {
                if (referenceImage) setExplainImageId(referenceImage.id);
              }}
            >
              {tr("EXIF")} ▾
            </PtButton>
          </div>
        </div>
      </div>

      <div className="pt-lens-bottom">
        <div className="pt-lens-individual">
          <div className="pt-field-label">{tr("Use individual parameters for images:")}</div>
          <div title={unbackedTooltip}>
            <table
              className="pt-lens-individual-table"
              aria-label={tr("Use individual parameters for images")}
            >
              <thead>
                <tr>
                  <th />
                  <th>{tr("Lens")}</th>
                  <th>{tr("Shift")}</th>
                  <th>{tr("Shear")}</th>
                  <th>{tr("Crop")}</th>
                </tr>
              </thead>
              <tbody>
                {project.images.slice(0, 8).map((image, index) => (
                  <tr key={image.id}>
                    <td className="pt-lens-individual-num">{index + 1}</td>
                    {["Lens", "Shift", "Shear", "Crop"].map((channel) => (
                      <td key={channel}>
                        <input
                          type="checkbox"
                          disabled
                          aria-label={`${tr(channel)} — ${index + 1}`}
                          title={unbackedTooltip}
                        />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
        <div className="pt-lens-portrait">
          <div className="pt-field-label">{tr("Camera portrait orientation:")}</div>
          <div className="pt-lens-portrait-toggles" title={unbackedTooltip}>
            <PtButton disabled ariaLabel={tr("Landscape orientation")}>
              <LandscapeIcon size={14} />
            </PtButton>
            <PtButton disabled ariaLabel={tr("Portrait orientation")}><PortraitIcon size={14} /></PtButton>
          </div>
        </div>
      </div>

      <PtDisclosure
        className="pt-lens-extras"
        label={tr("AuraStitch extras")}
        hint={tr("Lens-DB match/save and calibration for this project")}
        open={extrasOpen}
        onToggle={setExtrasOpen}
        bodyClassName="pt-lens-extras-body"
      >
          <div className="pt-lens-extras-db">
            <div className="pt-field-label">{tr("Lens database (this lens group)")}</div>
            <div className="pt-lens-extras-actions">
              <PtButton
                disabled={!referenceGroupId}
                onClick={() => void lensDbFlow.autoMatchLensDb()}
                title={tr("Match this lens group against the user lens database.")}
              >
                {tr("Auto-match")}
              </PtButton>
              <PtButton
                disabled={!referenceGroupId || !referenceImage?.exif}
                onClick={() => void lensDbFlow.saveLensGroupToLensDb()}
                title={tr("Save this lens group's parameters into the user lens database.")}
              >
                {tr("Save to lens database")}
              </PtButton>
              <PtButton
                disabled={!lensDbDecision}
                onClick={() => void lensDbFlow.clearLensDbDecision()}
                title={tr("Clear the stored lens-DB decision for this lens group.")}
              >
                {tr("Clear decision")}
              </PtButton>
              {lensDbDecision ? (
                <span className="pt-lens-decision">
                  {lensDbDecision.status === "matched"
                    ? `${lensDbDecision.candidate.entry_stable_id}/${lensDbDecision.candidate.variant_stable_id}`
                    : tr("no match stored")}
                </span>
              ) : null}
            </div>
          </div>
          <LensProfilesBindingsSection
            tr={tr}
            selectedProfile={(selectedProfile as LensProfileV1 | null) ?? null}
            profiles={sortedProfiles as LensProfileV1[]}
            lensGroups={viewLensGroups}
            bindings={bindings}
            statusByLensGroupId={statusByLensGroupIdMap}
            outOfSyncLensGroupIds={outOfSyncLensGroupIdList}
            sourceLabel={sourceLabel}
            onApplySelectedToAll={() => {
              void handleApplySelectedToAll();
            }}
            onReapplyOutOfSync={() => {
              void handleReapplyOutOfSync();
            }}
            onApplyProfileToLensGroup={(lensGroupId, profileId, locked) => {
              void handleApplyProfileToLensGroup(lensGroupId, profileId, locked);
            }}
            onReapplyLensGroupBinding={(lensGroupId) => {
              void handleReapplyLensGroupBinding(lensGroupId);
            }}
            onToggleLensGroupLock={(lensGroupId, profileId, locked) => {
              void handleToggleLensGroupLock(lensGroupId, profileId, locked);
            }}
          />
          <LensProfilesCalibrationSection
            tr={tr}
            lensGroups={lensGroups}
            calibLensGroupId={calibLensGroupId}
            onChangeCalibLensGroupId={(value) => {
              setCalibLensGroupId(value);
              setCalibResult(null);
              setCalibJustApplied(false);
            }}
            calibPreset={calibPreset}
            onChangeCalibPreset={setCalibPreset}
            onSolveCalibration={() => {
              void handleSolveCalibration();
            }}
            calibResult={calibResult}
            calibName={calibName}
            onChangeCalibName={setCalibName}
            calibApplyAfterSave={calibApplyAfterSave}
            onChangeCalibApplyAfterSave={setCalibApplyAfterSave}
            onSaveProfile={() => {
              void handleSaveCalibrationProfile();
            }}
            calibJustApplied={calibJustApplied}
            onRollbackCalibration={() => {
              void handleRollbackCalibration();
            }}
          />
      </PtDisclosure>

      <CreateFromLensGroupModal
        open={createFromGroupOpen}
        lensGroups={lensGroups}
        lensGroupId={createFromLensGroupId}
        profileName={createFromLensGroupName}
        error={createFromLensGroupError}
        tr={tr}
        onClose={() => setCreateFromGroupOpen(false)}
        onChangeLensGroupId={setCreateFromLensGroupId}
        onChangeProfileName={setCreateFromLensGroupName}
        onCreate={() => {
          void handleCreateFromLensGroup();
        }}
      />

      <MetadataExplainModal
        openImageId={explainImageId}
        images={project.images}
        lensGroupOverrides={project.lens_group_camera_overrides ?? {}}
        tr={tr}
        onClose={() => setExplainImageId(null)}
        metadataDisplayValue={metadataDisplayValue}
        metadataRawValue={metadataRawValue}
        metadataSourceLabel={metadataSourceLabel}
        overridePromptValue={overridePromptValue}
        fmtMetaNumber={fmtMetaNumber}
      />

      <LensDbReviewModal
        review={lensDbFlow.lensDbReview}
        selectedLensGroupId={referenceGroupId}
        tr={tr}
        onClose={() => lensDbFlow.setLensDbReview(null)}
        onSelectCandidate={(index) =>
          lensDbFlow.setLensDbReview((prev) => (prev ? { ...prev, selected_idx: index } : prev))
        }
        onPersistNoMatch={() => void lensDbFlow.persistLensDbNoMatch()}
        onApplyMatch={() => void lensDbFlow.applyLensDbMatch()}
      />

      <LensDbSaveModal
        open={lensDbFlow.lensDbSaveOpen}
        draft={lensDbFlow.lensDbSaveDraft}
        context={lensDbFlow.lensDbSaveContext}
        preview={lensDbFlow.lensDbSavePreview}
        busy={lensDbFlow.lensDbSaveBusy}
        error={lensDbFlow.lensDbSaveError}
        tr={tr}
        onClose={() => {
          lensDbFlow.closeLensDbSave();
        }}
        onDraftChange={lensDbFlow.setLensDbSaveDraft}
        onPreview={lensDbFlow.previewLensDbSave}
        onCommit={lensDbFlow.commitLensDbSave}
      />
      <LensDbSaveAuditNotice audit={lensDbFlow.lensDbSaveAudit} tr={tr} />
    </div>
  );
}
