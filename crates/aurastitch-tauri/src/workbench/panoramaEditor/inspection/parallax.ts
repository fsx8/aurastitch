import type {
  ParallaxPlaneV1,
  ParallaxRegionPolygonV1,
  ParallaxSettingsV1,
} from "../../../app/types";

export type ParallaxRectDialogState = {
  planeIndex: number;
  u0: string;
  v0: string;
  u1: string;
  v1: string;
};

export const DEFAULT_PARALLAX_SETTINGS: ParallaxSettingsV1 = {
  mode: "off",
  planes: [],
  depth_hints: {
    enabled: false,
    res_scale: 0.125,
    conf_min: 0.35,
    max_images: 6,
  },
  seam: {
    parallax_smoothness_weight: 0,
  },
};

export function normalizeParallax(
  settings: Partial<ParallaxSettingsV1> | null | undefined,
): ParallaxSettingsV1 {
  return {
    mode: String(settings?.mode ?? DEFAULT_PARALLAX_SETTINGS.mode),
    planes: Array.isArray(settings?.planes) ? settings.planes : [],
    depth_hints: {
      enabled: !!settings?.depth_hints?.enabled,
      res_scale: Number(
        settings?.depth_hints?.res_scale ?? DEFAULT_PARALLAX_SETTINGS.depth_hints.res_scale,
      ),
      conf_min: Number(
        settings?.depth_hints?.conf_min ?? DEFAULT_PARALLAX_SETTINGS.depth_hints.conf_min,
      ),
      max_images: Number(
        settings?.depth_hints?.max_images ?? DEFAULT_PARALLAX_SETTINGS.depth_hints.max_images,
      ),
    },
    seam: {
      parallax_smoothness_weight: Number(
        settings?.seam?.parallax_smoothness_weight ??
          DEFAULT_PARALLAX_SETTINGS.seam.parallax_smoothness_weight,
      ),
    },
  };
}

function createParallaxPlane(): ParallaxPlaneV1 {
  return {
    axis: "z",
    priority: 0,
    regions: [],
  };
}

export function buildRectRegion(values: {
  u0: number;
  v0: number;
  u1: number;
  v1: number;
}): ParallaxRegionPolygonV1 {
  const left = Math.max(0, Math.min(1, Math.min(values.u0, values.u1)));
  const right = Math.max(0, Math.min(1, Math.max(values.u0, values.u1)));
  const top = Math.max(0, Math.min(1, Math.min(values.v0, values.v1)));
  const bottom = Math.max(0, Math.min(1, Math.max(values.v0, values.v1)));

  return {
    polygon_uv: [
      [left, top],
      [right, top],
      [right, bottom],
      [left, bottom],
    ],
  };
}

export function buildPresetRegion(kind: "full" | "center"): ParallaxRegionPolygonV1 {
  return kind === "full"
    ? buildRectRegion({ u0: 0, v0: 0, u1: 1, v1: 1 })
    : buildRectRegion({ u0: 0.25, v0: 0.25, u1: 0.75, v1: 0.75 });
}

export function appendPlane(settings: ParallaxSettingsV1): ParallaxSettingsV1 {
  return {
    ...settings,
    planes: [...(settings.planes ?? []), createParallaxPlane()],
    mode: settings.mode === "off" ? "planes" : settings.mode,
  };
}

export function updatePlane(
  settings: ParallaxSettingsV1,
  planeIndex: number,
  updater: (plane: ParallaxPlaneV1) => ParallaxPlaneV1,
): ParallaxSettingsV1 {
  const nextPlanes = [...(settings.planes ?? [])];
  const currentPlane = nextPlanes[planeIndex];
  if (!currentPlane) return settings;
  nextPlanes[planeIndex] = updater(currentPlane);
  return { ...settings, planes: nextPlanes };
}

export function removePlane(settings: ParallaxSettingsV1, planeIndex: number): ParallaxSettingsV1 {
  const nextPlanes = [...(settings.planes ?? [])];
  nextPlanes.splice(planeIndex, 1);
  return { ...settings, planes: nextPlanes };
}

export function appendPlaneRegion(
  settings: ParallaxSettingsV1,
  planeIndex: number,
  region: ParallaxRegionPolygonV1,
): ParallaxSettingsV1 {
  const nextPlanes = [...(settings.planes ?? [])];
  if (!nextPlanes[planeIndex]) return settings;
  const regions = Array.isArray(nextPlanes[planeIndex].regions)
    ? nextPlanes[planeIndex].regions
    : [];
  nextPlanes[planeIndex] = {
    ...nextPlanes[planeIndex],
    regions: [...regions, region],
  };

  return {
    ...settings,
    planes: nextPlanes,
    mode: settings.mode === "off" ? "planes" : settings.mode,
  };
}

export function removePlaneRegion(
  settings: ParallaxSettingsV1,
  planeIndex: number,
  regionIndex: number,
): ParallaxSettingsV1 {
  return updatePlane(settings, planeIndex, (plane) => {
    const regions = [...(plane.regions ?? [])];
    regions.splice(regionIndex, 1);
    return { ...plane, regions };
  });
}
