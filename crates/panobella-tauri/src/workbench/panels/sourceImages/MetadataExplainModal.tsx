import React from "react";
import type {
  CameraMetadataOverrideV1,
  MetadataValueSource,
  ProjectImageV1,
} from "../../../app/types";
import { Modal } from "../../../components/dialogs/Modal";
import type { I18nVars } from "../../../i18n";

type MetadataField = "camera" | "lens" | "sensor" | "focal";

export function MetadataExplainModal(props: {
  openImageId: number | null;
  images: ProjectImageV1[];
  lensGroupOverrides: Record<string, CameraMetadataOverrideV1 | null>;
  tr: (key: string, vars?: I18nVars) => string;
  onClose: () => void;
  metadataDisplayValue: (image: ProjectImageV1, field: MetadataField) => string;
  metadataRawValue: (image: ProjectImageV1, field: MetadataField) => string;
  metadataSourceLabel: (value?: MetadataValueSource | null) => string;
  overridePromptValue: (value?: CameraMetadataOverrideV1 | null) => string;
  fmtMetaNumber: (value?: number | null, digits?: number) => string;
}) {
  const image =
    props.openImageId === null
      ? null
      : (props.images.find((candidate) => candidate.id === props.openImageId) ?? null);
  const exif = image?.exif ?? null;
  const lensGroupOverride = image?.lens_group_id
    ? (props.lensGroupOverrides[String(image.lens_group_id)] ?? null)
    : null;

  return (
    <Modal
      open={props.openImageId !== null}
      title={props.tr("Metadata provenance")}
      onClose={props.onClose}
      width="min(820px, 100%)"
    >
      {props.openImageId === null ? null : !image ? (
        <div className="text-base-content/60 text-xs">{props.tr("Image not found")}</div>
      ) : (
        <div className="text-base-content/80 text-xs">
          <div className="text-base-content/60 font-mono text-[11px]">{image.image.path}</div>
          <div className="mt-3 grid gap-2.5 md:grid-cols-2">
            <div className="rounded-box border-base-300 bg-base-100 border p-2.5">
              <div className="text-xs font-extrabold">{props.tr("Camera")}</div>
              <div className="mt-1.5">{props.metadataDisplayValue(image, "camera")}</div>
              <div className="text-base-content/55 mt-1">
                {props.tr("Raw")}: {props.metadataRawValue(image, "camera")}
              </div>
              <div className="text-base-content/55 mt-1">
                make {props.metadataSourceLabel(exif?.provenance?.make_name)}, model{" "}
                {props.metadataSourceLabel(exif?.provenance?.model_name)}
              </div>
              {exif?.matched_camera_sensor_db ? (
                <div className="text-success mt-1.5">
                  {props.tr("DB match: {id}", { id: exif.matched_camera_sensor_db.stable_id })}
                  <div className="text-success/80 mt-0.5 font-mono text-[11px]">
                    {exif.matched_camera_sensor_db.payload_hash}
                  </div>
                </div>
              ) : null}
            </div>
            <div className="rounded-box border-base-300 bg-base-100 border p-2.5">
              <div className="text-xs font-extrabold">{props.tr("Lens")}</div>
              <div className="mt-1.5">{props.metadataDisplayValue(image, "lens")}</div>
              <div className="text-base-content/55 mt-1">
                {props.tr("Raw")}: {props.metadataRawValue(image, "lens")}
              </div>
              <div className="text-base-content/55 mt-1">
                source {props.metadataSourceLabel(exif?.provenance?.lens_model)}
              </div>
            </div>
            <div className="rounded-box border-base-300 bg-base-100 border p-2.5">
              <div className="text-xs font-extrabold">{props.tr("Sensor")}</div>
              <div className="mt-1.5">{props.metadataDisplayValue(image, "sensor")}</div>
              <div className="text-base-content/55 mt-1">
                {props.tr("Raw")}: {props.metadataRawValue(image, "sensor")}
              </div>
              <div className="text-base-content/55 mt-1">
                source {props.metadataSourceLabel(exif?.provenance?.sensor_width_mm)}
              </div>
            </div>
            <div className="rounded-box border-base-300 bg-base-100 border p-2.5">
              <div className="text-xs font-extrabold">{props.tr("Focal")}</div>
              <div className="mt-1.5">{props.metadataDisplayValue(image, "focal")}</div>
              <div className="text-base-content/55 mt-1">
                {props.tr("Raw")}: {props.metadataRawValue(image, "focal")}
              </div>
              <div className="text-base-content/55 mt-1">
                {props.tr("35mm eq")}: {props.fmtMetaNumber(exif?.focal_length_35mm)} mm
              </div>
              <div className="text-base-content/55 mt-1">
                source {props.metadataSourceLabel(exif?.provenance?.focal_length_mm)}
              </div>
            </div>
          </div>

          <div className="border-base-300 mt-3 border-t pt-3">
            <div className="text-xs font-extrabold">{props.tr("Overrides")}</div>
            <div className="text-base-content/70 mt-1.5">
              {props.tr("Image override:")}{" "}
              {image.camera_metadata_override
                ? props.overridePromptValue(image.camera_metadata_override)
                : props.tr("(none)")}
            </div>
            <div className="text-base-content/70 mt-1.5">
              {props.tr("Lens group override:")}{" "}
              {lensGroupOverride
                ? props.overridePromptValue(lensGroupOverride)
                : props.tr("(none)")}
            </div>
          </div>

          {exif?.issues?.length ? (
            <div className="border-base-300 mt-3 border-t pt-3">
              <div className="text-error text-xs font-extrabold">{props.tr("Metadata issues")}</div>
              <div className="text-error mt-1.5">
                {exif.issues.map((issue, index: number) => (
                  <div key={index}>{issue.message}</div>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      )}
    </Modal>
  );
}
