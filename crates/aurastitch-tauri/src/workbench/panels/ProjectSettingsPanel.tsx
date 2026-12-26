import React from "react";
import { useShallow } from "zustand/react/shallow";
import { useSerializedDependency } from "../../app/hooks/useSerializedDependency";
import { useAppStore } from "../../app/store";
import type {
  MetadataPlacementModeV1,
  PhotometricSettingsV1,
  ProjectOptimizeV1,
  ProjectRigV1,
  ProjectStateResponse,
  StereoSettingsV1,
} from "../../app/types";
import { useDialogs } from "../../components/dialogs/useDialogs";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDisclosure } from "../widgets/PtDisclosure";
import { PtDropdown } from "../widgets/PtDropdown";
import { RigStereoPanel } from "./sourceImages/RigStereoPanel";

/**
 * Project Settings panel: the "'Align
 * Images' behavior" checklist mapped onto existing align-behavior settings,
 * the honest "Store relative paths" note, and the "AuraStitch extras" bottom
 * section hosting the rig/stereo workflow settings (§3.1, IPC unchanged).
 *
 * Field mapping: writable = "Images are already roughly
 * positioned" (metadata placement mode), "Optimize project"
 * (`optimize.optimize_poses`), "Roughly arrange images first" (metadata
 * placement enabled), "Level the horizon using orientation metadata"
 * (`metadata_placement.auto_level`, ADR-0017), "Perform automatic exposure
 * and color adjustment" (`photometric.exposure_comp`). Read-only indicators
 * (disabled, with tooltips) mark behaviors the engine performs
 * unconditionally: control-point generation, panorama fitting/projection
 * choice, EXIF orientation handling, relative-path storage. File naming and
 * templates have no preferences behind them and are left out.
 */
export function ProjectSettingsPanel() {
  const tr = useTr();
  const dialogs = useDialogs();
  const { state, selectedImageIds, applyProjectState, setError } = useAppStore(
    useShallow((store) => ({
      state: store.projectState,
      selectedImageIds: store.selectedImageIds,
      applyProjectState: store.applyProjectState,
      setError: store.setError,
    })),
  );
  const project = state?.project ?? null;

  // Rig/stereo drafts — same shape as the Source Images disclosure that this
  // extras section rehosts (content unchanged, IPC unchanged).
  const rigKey = useSerializedDependency(project?.rig ?? null);
  const stereoKey = useSerializedDependency(project?.stereo ?? null);
  const [rigDraft, setRigDraft] = React.useState<ProjectRigV1 | null>(project?.rig ?? null);
  const [stereoDraft, setStereoDraft] = React.useState<StereoSettingsV1 | null>(
    project?.stereo ?? null,
  );
  const [rigInstanceIndex, setRigInstanceIndex] = React.useState(0);
  const [extrasOpen, setExtrasOpen] = React.useState(false);

  React.useEffect(() => {
    setRigDraft(project?.rig ?? null);
    setRigInstanceIndex(0);
  }, [project?.rig, rigKey]);
  React.useEffect(() => {
    setStereoDraft(project?.stereo ?? null);
  }, [project?.stereo, stereoKey]);

  const requestSingleField = React.useCallback(
    async (opts: { title: string; label: string; initialValue?: string; confirmText?: string }) => {
      const values = await dialogs.form({
        title: opts.title,
        confirmText: opts.confirmText,
        fields: [
          {
            id: "value",
            label: opts.label,
            type: "text",
            initialValue: opts.initialValue ?? "",
          },
        ],
      });
      return values ? (values.value ?? "") : null;
    },
    [dialogs],
  );

  if (!project || !state) {
    return <div className="pt-panel-empty">{tr("No project loaded.")}</div>;
  }

  const placement = project.metadata_placement ?? {
    enabled: true,
    already_positioned_mode: "auto" as MetadataPlacementModeV1,
    detected_already_positioned: false,
    detection_reason: null,
    images: {},
  };
  const optimize: Partial<ProjectOptimizeV1> = project.optimize ?? {};
  const exposureAdjusted = String(project.photometric?.exposure_comp ?? "on") === "on";
  const straightened = (project.straighten_constraints?.length ?? 0) > 0;

  const unconditional = (what: string) =>
    tr(
      "AuraStitch performs this unconditionally during alignment: {what}. (Disabled = not a setting.)",
      { what },
    );

  const commitPlacement = async (patch: {
    enabled?: boolean;
    already_positioned_mode?: MetadataPlacementModeV1;
    auto_level?: boolean;
    level_from_lines?: boolean;
  }) => {
    setError(null);
    try {
      if (patch.enabled !== undefined) {
        const nextState = await appInvoke<ProjectStateResponse>(
          "project_set_metadata_placement_project_enabled",
          { enabled: patch.enabled },
        );
        applyProjectState(nextState);
      }
      if (patch.already_positioned_mode !== undefined) {
        const nextState = await appInvoke<ProjectStateResponse>(
          "project_set_metadata_placement_already_positioned_mode",
          { mode: patch.already_positioned_mode },
        );
        applyProjectState(nextState);
      }
      if (patch.auto_level !== undefined) {
        const nextState = await appInvoke<ProjectStateResponse>(
          "project_set_metadata_placement_auto_level",
          { enabled: patch.auto_level },
        );
        applyProjectState(nextState);
      }
      if (patch.level_from_lines !== undefined) {
        const nextState = await appInvoke<ProjectStateResponse>(
          "project_set_metadata_placement_level_from_lines",
          { enabled: patch.level_from_lines },
        );
        applyProjectState(nextState);
      }
    } catch (error) {
      setError(String(error));
    }
  };

  const commitOptimize = async (patch: Partial<ProjectOptimizeV1>) => {
    setError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_optimize", {
        settings: { ...optimize, ...patch } as ProjectOptimizeV1,
      });
      applyProjectState(nextState);
    } catch (error) {
      setError(String(error));
    }
  };

  const commitPhotometric = async (patch: Partial<PhotometricSettingsV1>) => {
    setError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_photometric", {
        settings: { ...project.photometric, ...patch },
      });
      applyProjectState(nextState);
    } catch (error) {
      setError(String(error));
    }
  };

  const resetDefaults = async () => {
    await commitPlacement({
      enabled: true,
      already_positioned_mode: "auto",
      auto_level: true,
      level_from_lines: true,
    });
    await commitOptimize({ optimize_poses: true });
    await commitPhotometric({ exposure_comp: "on" });
  };

  return (
    <div className="pt-project-settings" data-testid="project-settings-panel">
      <div className="pt-section-header">
        <h2>{tr("'Align Images' behavior")}</h2>
      </div>
      <div className="pt-ps-checklist">
        <div className="pt-ps-check-grid">
          <PtCheckbox
            label={tr("Generate control points")}
            checked
            disabled
            onChange={() => {}}
            title={unconditional(tr("control points are detected for every overlap pair"))}
          />
          <PtDropdown
            label={tr("Images are already roughly positioned (only search in overlapping images)")}
            value={placement.already_positioned_mode}
            options={[
              { value: "auto", label: tr("Auto") },
              { value: "on", label: tr("Yes") },
              { value: "off", label: tr("No") },
            ]}
            onChange={(value) =>
              void commitPlacement({ already_positioned_mode: value as MetadataPlacementModeV1 })
            }
            title={tr("Metadata placement overlap guidance for already-positioned capture sets.")}
          />
          <PtCheckbox
            label={tr("Optimize project")}
            checked={optimize.optimize_poses !== false}
            onChange={(checked) => void commitOptimize({ optimize_poses: checked })}
          />
          <PtCheckbox
            label={tr("Roughly arrange images first")}
            checked={placement.enabled !== false}
            onChange={(checked) => void commitPlacement({ enabled: checked })}
            title={tr("Uses the metadata-derived initial placement before solving.")}
          />
          <PtCheckbox
            label={tr("Level the horizon using orientation metadata (auto-level)")}
            checked={placement.auto_level !== false}
            onChange={(checked) => void commitPlacement({ auto_level: checked })}
            title={tr(
              "When yaw/pitch/roll priors exist for every image, rotates the solved world so the average prior-derived horizon is level. Changing it invalidates the stored camera solution (the inputs fingerprint changes), so the next align/render re-solves.",
            )}
          />
          <PtCheckbox
            label={tr("Use image lines for auto-level")}
            checked={placement.level_from_lines === true}
            disabled={placement.auto_level === false}
            onChange={(checked) => void commitPlacement({ level_from_lines: checked })}
            title={tr(
              "During alignment, look for a consistent sea horizon or upright structures if orientation metadata is unavailable.",
            )}
          />
          <PtCheckbox
            label={tr("Straighten panorama")}
            checked={straightened}
            disabled
            onChange={() => {}}
            title={tr(
              "Driven by straighten constraints (post-solve leveling); the constraint editor ships with the Control Points panel.",
            )}
          />
          <PtCheckbox
            label={tr("Fit panorama")}
            checked
            disabled
            onChange={() => {}}
            title={unconditional(tr("the output framing is computed from the solved cameras"))}
          />
          <PtCheckbox
            label={tr("Choose a suitable projection")}
            checked
            disabled
            onChange={() => {}}
            title={unconditional(tr("the projection defaults follow the capture geometry"))}
          />
          <PtCheckbox
            label={tr("Perform automatic exposure and color adjustment")}
            checked={exposureAdjusted}
            onChange={(checked) =>
              void commitPhotometric({ exposure_comp: checked ? "on" : "off" })
            }
          />
          <PtCheckbox
            label={tr("but only if alignment was successful")}
            checked
            disabled
            onChange={() => {}}
            title={unconditional(tr("the exposure pass only runs on a successful solve"))}
          />
        </div>
        <div className="pt-ps-reset">
          <PtButton onClick={() => void resetDefaults()}>{tr("Reset defaults")}</PtButton>
        </div>
      </div>

      <div className="pt-section-header">
        <h2>{tr("File storage")}</h2>
      </div>
      <div className="pt-ps-note-row">
        <PtCheckbox
          label={tr("Store relative paths of source images in project file")}
          checked
          disabled
          onChange={() => {}}
          title={tr(
            "AuraStitch always relativizes source-image paths against the project directory when aligning.",
          )}
        />
        <div className="pt-meta-note">
          {tr("(relative paths are resolved from the project file's location)")}
        </div>
      </div>

      <div className="pt-section-header">
        <h2>{tr("Miscellaneous")}</h2>
      </div>
      <div className="pt-ps-checklist">
        <PtCheckbox
          label={tr("Physically rotate images with EXIF Orientation tag upon loading")}
          checked
          disabled
          onChange={() => {}}
          title={unconditional(tr("EXIF orientation is honored at ingest"))}
        />
        <PtCheckbox
          label={tr(
            "Automatically initialize the lens settings using EXIF data when adding images",
          )}
          checked
          disabled
          onChange={() => {}}
          title={unconditional(
            tr("lens/camera metadata initializes from EXIF and the sensor database"),
          )}
        />
        <PtCheckbox
          label={tr(
            "Set the panorama to 360° equirectangular projection when loading a wide angle or spherical image",
          )}
          checked
          disabled
          onChange={() => {}}
          title={unconditional(
            tr("spherical/wide inputs default to the equirectangular projection"),
          )}
        />
        <PtCheckbox
          label={tr(
            "Position images automatically using metadata from the camera's orientation sensor",
          )}
          checked={placement.enabled !== false}
          onChange={(checked) => void commitPlacement({ enabled: checked })}
          title={tr(
            "Same switch as 'Roughly arrange images first' — the metadata placement priors.",
          )}
        />
      </div>

      <PtDisclosure
        className="pt-lens-extras"
        label={tr("AuraStitch extras")}
        hint={tr("Rig and stereo workflow settings")}
        open={extrasOpen}
        onToggle={setExtrasOpen}
        bodyClassName="pt-lens-extras-body"
      >
        <RigStereoPanel
          state={state}
          selectedImageIds={selectedImageIds}
          rigDraft={rigDraft}
          setRigDraft={setRigDraft}
          rigInstanceIndex={rigInstanceIndex}
          setRigInstanceIndex={setRigInstanceIndex}
          stereoDraft={stereoDraft}
          setStereoDraft={setStereoDraft}
          requestSingleField={requestSingleField}
          onError={setError}
          onUpdateState={applyProjectState}
          tr={tr}
        />
      </PtDisclosure>
    </div>
  );
}
