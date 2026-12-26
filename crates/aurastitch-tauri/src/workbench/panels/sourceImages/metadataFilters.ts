import type { CameraMetadataOverrideV1, ProjectImageV1 } from "../../../app/types";

export type MetadataFilterState = {
  text: string;
  missing: boolean;
  overrides: boolean;
  dbMatched: boolean;
};

function hasCompleteMetadata(image: ProjectImageV1) {
  const exif = image.exif ?? null;
  return !!(
    exif &&
    String(exif.make_name ?? "").trim() &&
    String(exif.model_name ?? "").trim() &&
    String(exif.lens_model ?? "").trim() &&
    typeof exif.focal_length_mm === "number" &&
    Number.isFinite(exif.focal_length_mm) &&
    typeof exif.sensor_width_mm === "number" &&
    Number.isFinite(exif.sensor_width_mm) &&
    typeof exif.sensor_height_mm === "number" &&
    Number.isFinite(exif.sensor_height_mm)
  );
}

function hasOverrides(
  image: ProjectImageV1,
  lensGroupOverrides: Record<string, CameraMetadataOverrideV1 | null>,
) {
  return !!(
    image.camera_metadata_override ||
    (image.lens_group_id && lensGroupOverrides[String(image.lens_group_id)])
  );
}

export function matchesMetadataFilter(
  image: ProjectImageV1,
  lensGroupOverrides: Record<string, CameraMetadataOverrideV1 | null>,
  filter: MetadataFilterState,
) {
  const exif = image.exif ?? null;
  const query = filter.text.trim().toLowerCase();

  if (filter.missing && hasCompleteMetadata(image)) return false;
  if (filter.overrides && !hasOverrides(image, lensGroupOverrides)) return false;
  if (filter.dbMatched && !exif?.matched_camera_sensor_db) return false;

  if (!query) return true;

  const haystack = [
    image.image.path,
    String(image.lens_group_id ?? ""),
    String(exif?.make_name ?? ""),
    String(exif?.model_name ?? ""),
    String(exif?.lens_model ?? ""),
  ]
    .join(" ")
    .toLowerCase();
  return haystack.includes(query);
}

export function filterMetadataImages(
  images: ProjectImageV1[],
  lensGroupOverrides: Record<string, CameraMetadataOverrideV1 | null>,
  filter: MetadataFilterState,
) {
  return images.filter((image) => matchesMetadataFilter(image, lensGroupOverrides, filter));
}
