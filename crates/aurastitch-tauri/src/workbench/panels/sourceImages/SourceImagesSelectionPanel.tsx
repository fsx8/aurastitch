import type { I18nVars } from "../../../i18n";
import type { MetadataPlacementPriorV1, MetadataValueSource } from "../../../app/types";
import React from "react";
import type {
  LensDbProjectDecisionV1,
  MetadataPlacementImageV1,
  MetadataPlacementModeV1,
  MetadataPlacementSettingsV1,
  ProjectImageV1,
} from "../../../app/types";

export function SourceImagesSelectionPanel(props: {
  tr: (key: string, vars?: I18nVars) => string;
  simpleMode: boolean;
  singleImage: ProjectImageV1 | null;
  selectedImages: ProjectImageV1[];
  selectedImageCount: number;
  selectedLensGroupId: string | null;
  lensGroupOverrideLabel: string;
  lensDbDecision: LensDbProjectDecisionV1 | null;
  metadataPlacement: MetadataPlacementSettingsV1;
  singlePlacement: MetadataPlacementImageV1 | null;
  selectedPlacementAllDisabled: boolean;
  setProjectMetadataPlacementEnabled: (enabled: boolean) => void;
  setImageMetadataPlacementEnabled: (enabled: boolean) => void;
  setAlreadyPositionedMode: (mode: MetadataPlacementModeV1) => void;
  forceMetadataReoptimize: () => void;
  metadataSourceLabel: (value?: MetadataValueSource | null) => string;
  placementSourceLabel: (value?: MetadataPlacementPriorV1["source_kind"] | null) => string;
  fmtMetaNumber: (value?: number | null, digits?: number) => string;
  overridePromptValue: (value?: ProjectImageV1["camera_metadata_override"] | null) => string;
  lensGroupOverrideActive: boolean;
}) {
  return (
    <div className="mb-3 rounded-box border border-warning/30 bg-warning/10 p-3">
      {props.singleImage ? (
        <>
          <div className="mb-1.5 text-sm font-bold">Camera metadata</div>
          <div className="grid gap-2 text-xs text-base-content/70 md:grid-cols-2 xl:grid-cols-3">
            <div>
              Camera: {props.singleImage.exif?.make_name ?? ""} {props.singleImage.exif?.model_name ?? ""}
              <div className="text-base-content/50">
                make {props.metadataSourceLabel(props.singleImage.exif?.provenance?.make_name)}, model{" "}
                {props.metadataSourceLabel(props.singleImage.exif?.provenance?.model_name)}
              </div>
            </div>
            <div>
              Lens: {props.singleImage.exif?.lens_model ?? ""}
              <div className="text-base-content/50">
                source {props.metadataSourceLabel(props.singleImage.exif?.provenance?.lens_model)}
              </div>
            </div>
            <div>
              Sensor: {props.fmtMetaNumber(props.singleImage.exif?.sensor_width_mm)} ×{" "}
              {props.fmtMetaNumber(props.singleImage.exif?.sensor_height_mm)} mm
              <div className="text-base-content/50">
                source {props.metadataSourceLabel(props.singleImage.exif?.provenance?.sensor_width_mm)}
              </div>
            </div>
            <div>
              Focal: {props.fmtMetaNumber(props.singleImage.exif?.focal_length_mm)} mm /{" "}
              {props.fmtMetaNumber(props.singleImage.exif?.focal_length_35mm)} mm eq
              <div className="text-base-content/50">
                source {props.metadataSourceLabel(props.singleImage.exif?.provenance?.focal_length_mm)}
              </div>
            </div>
            <div>
              Capture: {props.singleImage.exif?.capture_time ?? ""}
              <div className="text-base-content/50">
                source {props.metadataSourceLabel(props.singleImage.exif?.provenance?.capture_time)}
              </div>
            </div>
            <div>
              Orientation: {props.singleImage.exif?.orientation ?? ""}
              <div className="text-base-content/50">
                source {props.metadataSourceLabel(props.singleImage.exif?.provenance?.orientation)}
              </div>
            </div>
          </div>
          {props.singleImage.exif?.matched_camera_sensor_db ? (
            <div className="mt-2 text-xs text-base-content/60">
              DB match: {props.singleImage.exif.matched_camera_sensor_db.stable_id}
            </div>
          ) : null}
          <div className="mt-2 text-xs text-base-content/60">
            Image override:{" "}
            {props.singleImage.camera_metadata_override
              ? props.overridePromptValue(props.singleImage.camera_metadata_override)
              : "(none)"}
          </div>
        </>
      ) : (
        <>
          <div className="mb-1.5 text-sm font-bold">{props.tr("Selection summary")}</div>
          <div className="text-xs text-base-content/70">
            {props.tr("{count} images selected for bulk metadata, placement, and grouping actions.", {
              count: props.selectedImages.length,
            })}
          </div>
          <div className="mt-2 text-xs text-base-content/60">
            {props.tr("Image overrides in selection: {count}", {
              count: props.selectedImages.filter((image) => !!image.camera_metadata_override).length,
            })}
          </div>
        </>
      )}

      {!props.simpleMode ? (
        <>
          <div className="mt-2.5 border-t border-warning/20 pt-2.5">
            <div className="mb-1.5 text-sm font-bold">Metadata placement</div>
            <div className="grid gap-2 text-xs text-base-content/70 md:grid-cols-2 xl:grid-cols-3">
              <div>
                Project: {props.metadataPlacement.enabled ? "enabled" : "disabled"}
                <div className="text-base-content/50">
                  overlap guidance {props.metadataPlacement.already_positioned_mode}
                  {props.metadataPlacement.detected_already_positioned ? " - detected" : ""}
                </div>
              </div>
              <div>
                Image:{" "}
                {props.singleImage
                  ? props.singlePlacement?.enabled === false
                    ? "disabled"
                    : props.singlePlacement?.prior
                      ? "using metadata"
                      : "no placement metadata"
                  : props.tr("selection-level bulk controls")}
                <div className="text-base-content/50">
                  {props.singleImage
                    ? `source ${props.placementSourceLabel(props.singlePlacement?.prior?.source_kind)}${
                        typeof props.singlePlacement?.prior?.confidence === "number"
                          ? ` - confidence ${Math.round(props.singlePlacement.prior.confidence * 100)}%`
                          : ""
                      }`
                    : props.tr("Applies to the entire current selection")}
                </div>
              </div>
              <div>
                Pose:{" "}
                {props.singleImage
                  ? `yaw ${props.fmtMetaNumber(props.singlePlacement?.prior?.yaw_deg)} / pitch ${props.fmtMetaNumber(
                      props.singlePlacement?.prior?.pitch_deg
                    )} / roll ${props.fmtMetaNumber(props.singlePlacement?.prior?.roll_deg)}`
                  : props.tr("Per-image values remain visible when a single image is selected")}
                <div className="text-base-content/50">
                  {props.singleImage
                    ? `tags ${
                        (props.singlePlacement?.prior?.tags_used?.length ?? 0) > 0
                          ? props.singlePlacement?.prior?.tags_used?.join(", ")
                          : "(none)"
                      }`
                    : props.tr("Selection count: {count}", { count: props.selectedImages.length })}
                </div>
              </div>
            </div>
            {props.metadataPlacement.detection_reason ? (
              <div className="mt-2 text-xs text-base-content/60">{props.metadataPlacement.detection_reason}</div>
            ) : null}
            {props.singlePlacement?.warning ? (
              <div className="mt-1 text-xs text-error">{props.singlePlacement.warning}</div>
            ) : null}
            <div className="mt-2 flex flex-wrap items-center gap-2">
              <button
                className="btn btn-sm"
                onClick={() => props.setProjectMetadataPlacementEnabled(!props.metadataPlacement.enabled)}
              >
                {props.metadataPlacement.enabled ? "Disable project placement" : "Enable project placement"}
              </button>
              <button
                className="btn btn-sm"
                disabled={props.selectedImageCount === 0}
                onClick={() => props.setImageMetadataPlacementEnabled(props.selectedPlacementAllDisabled)}
              >
                {props.selectedImageCount > 1
                  ? props.selectedPlacementAllDisabled
                    ? props.tr("Enable placement for selection")
                    : props.tr("Disable placement for selection")
                  : props.singlePlacement?.enabled === false
                    ? props.tr("Enable image placement")
                    : props.tr("Disable image placement")}
              </button>
              <label className="flex items-center gap-1.5 text-xs text-base-content/70">
                Overlap guidance
                <select
                  className="select select-bordered select-sm"
                  aria-label="metadata-already-positioned-mode"
                  value={props.metadataPlacement.already_positioned_mode}
                  onChange={(event) =>
                    props.setAlreadyPositionedMode(event.target.value as MetadataPlacementModeV1)
                  }
                >
                  <option value="auto">auto</option>
                  <option value="on">on</option>
                  <option value="off">off</option>
                </select>
              </label>
              <button className="btn btn-sm" disabled={!props.metadataPlacement.enabled} onClick={props.forceMetadataReoptimize}>
                Force re-optimize
              </button>
            </div>
            {props.selectedImageCount > 1 ? (
              <div className="mt-1.5 text-xs text-base-content/60">
                {props.tr("Selection: {count} images", { count: props.selectedImageCount })}
              </div>
            ) : null}
          </div>

          {props.selectedLensGroupId ? (
            <div className="mt-1 text-xs text-base-content/60">
              Lens group override `{props.selectedLensGroupId}`:{" "}
              {props.lensGroupOverrideActive ? props.lensGroupOverrideLabel : "(none)"}
            </div>
          ) : null}

          {props.selectedLensGroupId ? (
            <div className="mt-1 text-xs text-base-content/60">
              Lens DB decision `{props.selectedLensGroupId}`:{" "}
              {props.lensDbDecision
                ? props.lensDbDecision.status === "matched"
                  ? `${props.lensDbDecision.candidate.entry_stable_id}/${props.lensDbDecision.candidate.variant_stable_id}`
                  : `no match (${props.lensDbDecision.reason})`
                : "(none)"}
            </div>
          ) : null}
        </>
      ) : null}

      {(props.singleImage?.exif?.issues?.length ?? 0) > 0 ? (
        <div className="mt-2 text-xs text-error">
          {props.singleImage?.exif?.issues?.map((issue, index) => (
            <div key={index}>{issue.message}</div>
          ))}
        </div>
      ) : null}
    </div>
  );
}
