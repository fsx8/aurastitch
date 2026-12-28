/** What is known about a lens group, from its photos and the solve. */

import type { PanobellaProjectV1 } from "../../../app/types";
import { referenceImageOf } from "./useLensTools";

const SENSOR_DIAG_35MM = 43.27;

export type SourceValues = {
  focalMm: number | null;
  k1: number | null;
  k2: number | null;
  k3: number | null;
  cx: number | null;
  cy: number | null;
  sensorWidthMm: number | null;
  sensorHeightMm: number | null;
};

export function groupValues(project: PanobellaProjectV1, groupId: string | null): SourceValues {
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

export function profileValues(project: PanobellaProjectV1, profileId: string): SourceValues | null {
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

export function lensGeometry(values: SourceValues, size: { width: number; height: number } | null) {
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
  return { sensorDiag, crop, hfov, shiftLong, shiftShort };
}
