/**
 * Renderer scene model: the per-image data the live
 * renderer consumes — pose (world-from-camera rotation), intrinsics, size,
 * solved gain, visibility. Framework-free; the PE window syncs this from
 * `ProjectStateResponse` (`interop`), and per-image drag mutates a pose entry
 * directly (instant re-warp) before the debounced IPC commit.
 */

import type { CameraIntrinsics } from "../math/lens";
import type { Mat3, Vec3 } from "../math/projections";

export type SceneImage = {
  /** Project image id (`images[i].id` / `camera_solution.poses` key). */
  id: number;
  /** Row-major world-from-camera rotation (`CameraPose.rotation`). */
  rotWorldFromCam: Mat3;
  intrinsics: CameraIntrinsics;
  imgW: number;
  imgH: number;
  /** Solved per-image gain (linear light); §5.2 read, fallback 1. */
  gainRgb: [number, number, number];
  /** What clipped white becomes in the panorama (`photometric/clip.rs`). */
  whiteRgb: [number, number, number];
  /** Viewpoint correction translation, if solved. */
  translation: [number, number, number] | null;
  /** Viewpoint plane axis (project `optimize.viewpoint_plane_axis`). */
  planeAxis: string;
  /** Layer visibility (layers popover). Hidden images never draw. */
  visible: boolean;
  enabled: boolean;
  /** Display order — warped mode draws last-on-top by index. */
  order: number;
};

export type DisplayMode = "warped" | "blended" | "seams" | "wires";

export type SceneView = {
  /** Output projection (`editor.projection`). */
  projection: string;
  settings: {
    equirectangular_compression: number;
    cylindrical_compression: number;
    mercator_compression: number;
    vedutismo_compression: number;
  };
  baseW: number;
  baseH: number;
  /** Crop offset in base pixels (the crop rect's x/y); rendering covers the
   * full base view so the crop rect shows as an overlay. */
  cropX: number;
  cropY: number;
  rectilinearHfovDeg: number;
  /** Row-major global rotation (yaw/pitch/roll). */
  globalRot: Mat3;
  viewOffsetU: number;
  viewOffsetV: number;
};

export function identityMatrix(): Mat3 {
  return [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
  ];
}

export class Scene {
  images: SceneImage[] = [];
  view: SceneView = {
    projection: "spherical",
    settings: {
      equirectangular_compression: 0,
      cylindrical_compression: 0,
      mercator_compression: 0,
      vedutismo_compression: 0,
    },
    baseW: 2048,
    baseH: 1024,
    cropX: 0,
    cropY: 0,
    rectilinearHfovDeg: 90,
    globalRot: identityMatrix(),
    viewOffsetU: 0,
    viewOffsetV: 0,
  };
  displayMode: DisplayMode = "warped";
  /** View-level exposure multiplier (linear, pre-encode; the EV slider). */
  exposureScale = 1;
  /** Live crop rect in base coordinates (PE drag state; committed via IPC). */
  cropRect: { x: number; y: number; width: number; height: number } | null = null;
  /** Read: fresh SeamMap label map (output-space labels per pixel) for
   * the seams mode; null → footprint-boundary fallback look. */
  seamLabels: { width: number; height: number; labels: number[] } | null = null;

  getImage(id: number): SceneImage | undefined {
    return this.images.find((img) => img.id === id);
  }

  /** Images that pass the cull inputs (enabled + layer-visible). */
  drawable(): SceneImage[] {
    return this.images.filter((img) => img.enabled && img.visible);
  }

  /** Projected center bearing of an image (marker anchor). */
  imageCenterBearing(image: SceneImage): Vec3 {
    const r = image.rotWorldFromCam;
    // R^T * (0,0,1) = third row of R.
    return [r[2][0], r[2][1], r[2][2]];
  }
}

/**
 * Single source of truth for "the seam label map is usable" — the GL display
 * pass (which silently falls back to no seam indication) and the SVG overlay
 * fallback (which draws seam lines itself) must agree, or a malformed map
 * yields NEITHER. (Review follow-up, 2026-10-01.)
 */
export function seamMapIsValid(
  map: { width: number; height: number; labels: number[] } | null,
): map is { width: number; height: number; labels: number[] } {
  return !!map && map.width > 0 && map.height > 0 && map.labels.length === map.width * map.height;
}
