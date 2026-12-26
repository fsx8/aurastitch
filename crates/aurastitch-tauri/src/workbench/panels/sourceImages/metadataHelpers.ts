import type {
  CameraMetadataOverrideV1,
  MetadataPlacementPriorV1,
  MetadataValueSource,
  ProjectImageV1,
} from "../../../app/types";
import type { I18nVars } from "../../../i18n";

export function metadataSourceLabel(value?: MetadataValueSource | null) {
  return value ?? "missing";
}

export function metadataSourceTone(value?: MetadataValueSource | null) {
  switch (value ?? "missing") {
    case "database":
      return "border-success/30 bg-success/10 text-success";
    case "override":
      return "border-warning/40 bg-warning/15 text-warning";
    case "xmp":
    case "raw":
    case "exif":
      return "border-info/30 bg-info/10 text-info";
    default:
      return "border-base-300 bg-base-200 text-base-content/60";
  }
}

export function fmtMetaNumber(value?: number | null, digits = 1) {
  return typeof value === "number" && Number.isFinite(value) ? value.toFixed(digits) : "";
}

export function sameOverride(values: Array<CameraMetadataOverrideV1 | null | undefined>) {
  if (values.length === 0) return null;
  const first = values[0] ?? null;
  const key = JSON.stringify(first ?? null);
  return values.every((value) => JSON.stringify(value ?? null) === key) ? first : null;
}

export function metadataDisplayValue(
  image: ProjectImageV1,
  field: "camera" | "lens" | "sensor" | "focal",
) {
  const exif = image.exif ?? null;
  switch (field) {
    case "camera":
      return (
        `${String(exif?.make_name ?? "")} ${String(exif?.model_name ?? "")}`.trim() || "(missing)"
      );
    case "lens":
      return String(exif?.lens_model ?? "") || "(missing)";
    case "sensor": {
      const width = fmtMetaNumber(exif?.sensor_width_mm);
      const height = fmtMetaNumber(exif?.sensor_height_mm);
      return width || height ? `${width} × ${height} mm` : "(missing)";
    }
    case "focal":
      return typeof exif?.focal_length_mm === "number" && Number.isFinite(exif.focal_length_mm)
        ? `${fmtMetaNumber(exif.focal_length_mm)} mm`
        : "(missing)";
  }
}

export function metadataRawValue(
  image: ProjectImageV1,
  field: "camera" | "lens" | "sensor" | "focal",
) {
  const raw = image.source_metadata ?? null;
  if (!raw) return "(missing)";
  switch (field) {
    case "camera":
      return `${String(raw.make_name ?? "")} ${String(raw.model_name ?? "")}`.trim() || "(missing)";
    case "lens":
      return String(raw.lens_model ?? "") || "(missing)";
    case "sensor": {
      const width = fmtMetaNumber(raw.sensor_width_mm);
      const height = fmtMetaNumber(raw.sensor_height_mm);
      return width || height ? `${width} × ${height} mm` : "(missing)";
    }
    case "focal":
      return typeof raw.focal_length_mm === "number" && Number.isFinite(raw.focal_length_mm)
        ? `${fmtMetaNumber(raw.focal_length_mm)} mm`
        : "(missing)";
  }
}

export function metadataIndicators(
  image: ProjectImageV1,
  tr: (key: string, vars?: I18nVars) => string,
) {
  const exif = image.exif ?? null;
  return [
    {
      key: "camera",
      label: tr("Camera"),
      value: metadataDisplayValue(image, "camera"),
      source: exif?.provenance?.make_name ?? exif?.provenance?.model_name ?? null,
    },
    {
      key: "lens",
      label: tr("Lens"),
      value: metadataDisplayValue(image, "lens"),
      source: exif?.provenance?.lens_model ?? null,
    },
    {
      key: "sensor",
      label: tr("Sensor"),
      value: metadataDisplayValue(image, "sensor"),
      source: exif?.provenance?.sensor_width_mm ?? exif?.provenance?.sensor_height_mm ?? null,
    },
    {
      key: "focal",
      label: tr("Focal"),
      value: metadataDisplayValue(image, "focal"),
      source: exif?.provenance?.focal_length_mm ?? null,
    },
  ];
}

export function placementSourceLabel(value?: MetadataPlacementPriorV1["source_kind"] | null) {
  switch (value) {
    case "drone":
      return "drone";
    case "phone_imu":
      return "phone IMU";
    case "pano_xmp":
      return "pano XMP";
    case "compass":
      return "compass";
    default:
      return "generic";
  }
}

export function overridePromptValue(value?: CameraMetadataOverrideV1 | null) {
  return [
    value?.camera_make ?? "",
    value?.camera_model ?? "",
    value?.lens_name ?? "",
    value?.sensor_width_mm ?? "",
    value?.sensor_height_mm ?? "",
  ].join(",");
}
