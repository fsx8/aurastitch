import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { LandscapeIcon, PortraitIcon } from "../icons";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDisclosure } from "../widgets/PtDisclosure";
import { PtDropdown } from "../widgets/PtDropdown";
import { LensProfileList } from "./lensSettings/LensProfileList";
import { LensToolDialogs, LensTools } from "./lensSettings/LensTools";
import { useLensTools, useReferenceImageSize } from "./lensSettings/useLensTools";
import { groupValues, lensGeometry, profileValues } from "./lensSettings/values";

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

function fmtNum(value: number | null | undefined, digits = 3): string {
  if (value == null || !Number.isFinite(value)) return "";
  return new Intl.NumberFormat(undefined, { maximumFractionDigits: digits }).format(value);
}

export function LensSettingsPanel() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const setLensDatabaseOpen = useAppStore((store) => store.setLensDatabaseOpen);
  const setCameraDatabaseOpen = useAppStore((store) => store.setCameraDatabaseOpen);
  const project = projectState?.project ?? null;

  const [selectedProfileId, setSelectedProfileId] = React.useState<string | null>(null);
  const [extrasOpen, setExtrasOpen] = React.useState(true);

  const tools = useLensTools({
    project,
    selectedProfileId,
    onSelectProfile: setSelectedProfileId,
  });
  const { referenceGroupId, referenceImage, referencePath } = tools;
  const size = useReferenceImageSize(referencePath);

  if (!project) {
    return <div className="pt-panel-empty">{tr("No project loaded.")}</div>;
  }

  const profiles = project.lens_profiles ?? [];
  const globalValues = groupValues(project, referenceGroupId);
  const values =
    (selectedProfileId ? profileValues(project, selectedProfileId) : null) ?? globalValues;

  const { sensorDiag, crop, hfov, shiftLong, shiftShort } = lensGeometry(values, size);

  const unbackedTooltip = tr(
    "Not available yet — the control is disabled rather than showing fake values.",
  );
  const readOnlyTooltip = tr(
    "Solved/EXIF value — changes through Align, Optimize, calibration, or lens-DB matches.",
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
        },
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
          <LensProfileList
            profiles={profiles}
            selectedId={selectedProfileId}
            onSelect={setSelectedProfileId}
            tools={tools}
          >
            {selectedProfileId ? (
              <PtButton
                title={tr("Apply this profile's values to the first lens group.")}
                onClick={() => void applySelectedProfile()}
              >
                {tr("Apply")}
              </PtButton>
            ) : null}
          </LensProfileList>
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
                "Input lens projection: Rectilinear (pinhole + radial distortion), Circular fisheye, or Full-frame fisheye (equidistant). A lens-database match seeds the default; switching resets the distortion coefficients.",
              )}
              ariaLabel={tr("Lens type")}
            />
            <PtButton
              onClick={() => setLensDatabaseOpen(true)}
              title={tr("Open the Lens Database")}
            >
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
                "From the source EXIF — edit through the camera metadata override (Source Images) or the camera database.",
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
                if (referenceImage) tools.setExplainImageId(referenceImage.id);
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
            <PtButton disabled ariaLabel={tr("Portrait orientation")}>
              <PortraitIcon size={14} />
            </PtButton>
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
        <LensTools tools={tools} />
      </PtDisclosure>

      <LensToolDialogs project={project} tools={tools} />
    </div>
  );
}
