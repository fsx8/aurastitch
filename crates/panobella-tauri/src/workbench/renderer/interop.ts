/**
 * Project-state → Scene sync. Pure functions:
 * the PE window calls `syncSceneFromProject` whenever a `ProjectStateResponse`
 * arrives, and per-image drag mutates `scene` directly between commits.
 */

import type {
  PanobellaProjectV1,
  CameraPoseV1,
  ProjectionSettingsV1,
  ProjectStateResponse,
} from "../../app/types";
import { rotationMatrixFromYawPitchRollDeg } from "../math/euler";
import { identityMatrix, Scene, type SceneImage } from "./core/Scene";
import type { DisplayMode } from "./core/Scene";
import type { CameraIntrinsics } from "./math/lens";
import type { ProjectionId, ProjectionSettings } from "./math/projections";
import type { Mat3 } from "./math/projections";

export type RenderExtras = {
  /** Read: solved per-image gains keyed by image id (string keys, like
   * `camera_solution.poses`). Missing entries fall back to project overrides
   * and then 1. */
  gains?: Record<string, [number, number, number]> | null;
  /** Read: fresh SeamMap label map (w,h,labels) or null → footprint
   * boundary fallback in the seams mode. Wire shape matches the backend
   * `RenderExtrasSnapshot.seam` (`SeamLabelMapSnapshot`). */
  seam?: { width: number; height: number; labels: number[] } | null;
};

function poseRotation(pose: CameraPoseV1 | undefined): Mat3 {
  if (!pose) return identityMatrix();
  const r = pose.rotation;
  return [
    [r[0][0], r[0][1], r[0][2]],
    [r[1][0], r[1][1], r[1][2]],
    [r[2][0], r[2][1], r[2][2]],
  ];
}

function intrinsicsFor(pose: CameraPoseV1 | undefined, fallbackFocal: number): CameraIntrinsics {
  const lens = pose?.lens as
    | {
        fx?: number;
        fy?: number;
        cx?: number;
        cy?: number;
        k1?: number;
        k2?: number;
        k3?: number;
        p1?: number;
        p2?: number;
        kind?: unknown;
        fisheye?: { format?: unknown; fov_deg?: unknown } | null;
      }
    | null
    | undefined;
  if (
    lens &&
    typeof lens.fx === "number" &&
    typeof lens.fy === "number" &&
    typeof lens.cx === "number" &&
    typeof lens.cy === "number"
  ) {
    // ADR-0022: carry the input lens model through to the renderer math.
    // The Rust wire uses the variant names ("FisheyeEquidistant"; format
    // "Circular"/"Fullframe"); legacy projects omit `kind` entirely and stay
    // on the pinhole+radtan path. A malformed fisheye payload degrades to
    // the default circle params (circular 180°) like the Rust serde default.
    const fisheyeRaw = lens.fisheye;
    const fisheye =
      fisheyeRaw && typeof fisheyeRaw.fov_deg === "number" && Number.isFinite(fisheyeRaw.fov_deg)
        ? {
            format:
              fisheyeRaw.format === "Fullframe" ? ("Fullframe" as const) : ("Circular" as const),
            fov_deg: fisheyeRaw.fov_deg,
          }
        : { format: "Circular" as const, fov_deg: 180 };
    return {
      kind: "lens",
      lens: {
        fx: lens.fx,
        fy: lens.fy,
        cx: lens.cx,
        cy: lens.cy,
        k1: lens.k1 ?? 0,
        k2: lens.k2 ?? 0,
        k3: lens.k3 ?? 0,
        p1: lens.p1 ?? 0,
        p2: lens.p2 ?? 0,
        kind: lens.kind === "FisheyeEquidistant" ? "FisheyeEquidistant" : "PinholeRadtan",
        fisheye,
      },
    };
  }
  const focal = pose?.focal_length_px ?? fallbackFocal;
  return { kind: "pinhole", focalLengthPx: focal > 0 ? focal : 1000 };
}

function settingsOf(s: ProjectionSettingsV1 | undefined): ProjectionSettings {
  return {
    equirectangular_compression: s?.equirectangular_compression ?? 0,
    cylindrical_compression: s?.cylindrical_compression ?? 0,
    mercator_compression: s?.mercator_compression ?? 0,
    vedutismo_compression: s?.vedutismo_compression ?? 0,
  };
}

/** Image intrinsic sizes are unknown until their proxy loads; the lens model
 * needs them for the principal point, so fall back to the bounded proxy size
 * used for upload (the engine's cx/cy use the source size — a mismatch only
 * shifts the principal point for radtan lenses, and the proxy keeps its
 * aspect; documented fallback in NOTES). */
const FALLBACK_IMG_W = 1024;
const FALLBACK_IMG_H = 768;

/** Per-image intrinsic sizes discovered by texture uploads (id → [w,h]). */
export const imageSizeRegistry = new Map<number, [number, number]>();

export function syncSceneFromProject(
  scene: Scene,
  projectState: ProjectStateResponse | null,
  extras: RenderExtras | null,
  hiddenImageIds: Set<number> | null,
): void {
  const project = projectState?.project ?? null;
  if (!project) return;
  applyProjectToScene(scene, project, extras, hiddenImageIds);
}

/** Mirrors `white_level` in `photometric/clip.rs`: the brightest gain of the
 * enabled images in each channel, at most one. */
export function whiteLevel(
  images: Pick<SceneImage, "enabled" | "gainRgb">[],
): [number, number, number] {
  const gains = images.filter((image) => image.enabled).map((image) => image.gainRgb);
  if (gains.length === 0) return [1, 1, 1];
  const channel = (c: 0 | 1 | 2) => Math.min(1, Math.max(...gains.map((gain) => gain[c])));
  return [channel(0), channel(1), channel(2)];
}

export function applyProjectToScene(
  scene: Scene,
  project: PanobellaProjectV1,
  extras: RenderExtras | null,
  hiddenImageIds: Set<number> | null,
): void {
  const editor = project.editor;
  const poses = project.camera_solution?.poses ?? {};
  const planeAxis = project.optimize?.viewpoint_plane_axis ?? "z";
  const fallbackFocal = editor.output_width * 0.8;

  scene.images = project.images.map((image, index) => {
    const pose = poses[String(image.id)];
    const gainOverride = image.exposure_gain_rgb ?? null;
    const gainSolved = extras?.gains?.[String(image.id)] ?? null;
    const gainRgb = gainSolved ?? gainOverride ?? [1, 1, 1];
    const size = imageSizeRegistry.get(image.id) ?? [FALLBACK_IMG_W, FALLBACK_IMG_H];
    const sceneImage: SceneImage = {
      id: image.id,
      rotWorldFromCam: poseRotation(pose),
      intrinsics: intrinsicsFor(pose, fallbackFocal),
      imgW: size[0],
      imgH: size[1],
      gainRgb: [gainRgb[0], gainRgb[1], gainRgb[2]],
      whiteRgb: [1, 1, 1],
      translation: pose?.translation ?? null,
      planeAxis,
      visible: !(hiddenImageIds?.has(image.id) ?? false),
      enabled: image.enabled,
      order: index,
    };
    return sceneImage;
  });
  const white = whiteLevel(scene.images);
  for (const image of scene.images) image.whiteRgb = white;

  scene.view = {
    projection: normalizeProjectionId(editor.projection),
    settings: settingsOf(editor.projection_settings),
    baseW: Math.max(2, editor.output_width),
    baseH: Math.max(2, editor.output_height),
    cropX: editor.crop_rect?.x ?? 0,
    cropY: editor.crop_rect?.y ?? 0,
    rectilinearHfovDeg: editor.rectilinear_hfov_deg ?? 90,
    globalRot: rotationMatrixFromYawPitchRollDeg(
      editor.global_yaw_deg,
      editor.global_pitch_deg,
      editor.global_roll_deg,
    ),
    viewOffsetU: editor.view_offset_u ?? 0,
    viewOffsetV: editor.view_offset_v ?? 0,
  };
  scene.cropRect = editor.crop_rect
    ? {
        x: editor.crop_rect.x,
        y: editor.crop_rect.y,
        width: editor.crop_rect.width,
        height: editor.crop_rect.height,
      }
    : null;
  scene.seamLabels = extras?.seam ?? null;
}

/** Live pose edit (per-image drag): mutate one image's rotation in place. */
export function applyLivePoseDelta(
  scene: Scene,
  imageId: number,
  yawDeltaDeg: number,
  pitchDeltaDeg: number,
): void {
  const image = scene.getImage(imageId);
  if (!image) return;
  // Compose the drag rotation *after* the current pose (world-space delta):
  // R' = R_yaw(pitchDelta) * R_pitch(yawDelta) * R … applied so the dragged
  // bearing follows the pointer. The composite uses the engine's yaw→pitch
  // order; deltas are small so the order effect is negligible within a drag.
  const delta = rotationMatrixFromYawPitchRollDeg(yawDeltaDeg, pitchDeltaDeg, 0);
  image.rotWorldFromCam = mulMat(delta, image.rotWorldFromCam);
}

function mulMat(a: Mat3, b: Mat3): Mat3 {
  const out: Mat3 = [
    [0, 0, 0],
    [0, 0, 0],
    [0, 0, 0],
  ];
  for (let r = 0; r < 3; r++) {
    for (let c = 0; c < 3; c++) {
      out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
    }
  }
  return out;
}

export function parseDisplayMode(value: string | null): DisplayMode {
  switch (value) {
    case "blended":
    case "seams":
    case "wires":
      return value;
    default:
      return "warped";
  }
}

/**
 * Wire → renderer projection id. The project serializes the Rust enum
 * variant names ("Spherical", "TransverseEquirectangular", ...); the
 * renderer uses snake_case ids; the editor IPC takes dashed keys
 * (`parse_projection`).
 */
export function normalizeProjectionId(value: string): ProjectionId {
  const v = (value || "spherical").trim().toLowerCase();
  const dashed = v.replace(/_/g, "-");
  const table: Record<string, ProjectionId> = {
    spherical: "spherical",
    equirectangular: "spherical",
    cylindrical: "cylindrical",
    mercator: "mercator",
    "transverse-equirectangular": "transverse_equirectangular",
    "transverse-cylindrical": "transverse_cylindrical",
    "transverse-mercator": "transverse_mercator",
    rectilinear: "rectilinear",
    "circular-fisheye": "circular_fisheye",
    circular: "circular_fisheye",
    "fullframe-fisheye": "fullframe_fisheye",
    fullframe: "fullframe_fisheye",
    vedutismo: "vedutismo",
    "transverse-vedutismo": "transverse_vedutismo",
    stereographic: "stereographic",
    "stereographic-down": "stereographic_down",
  };
  if (table[dashed]) return table[dashed];
  // PascalCase variant names from the project JSON.
  if (dashed.startsWith("transverse")) {
    if (dashed.includes("vedut")) return "transverse_vedutismo";
    if (dashed.includes("merc")) return "transverse_mercator";
    if (dashed.includes("cyl")) return "transverse_cylindrical";
    return "transverse_equirectangular";
  }
  if (dashed.includes("spherical") || dashed.includes("equirect")) return "spherical";
  if (dashed.includes("stereographic"))
    return dashed.includes("down") ? "stereographic_down" : "stereographic";
  if (dashed.includes("vedut")) return "vedutismo";
  if (dashed.includes("merc")) return "mercator";
  if (dashed.includes("fullframe")) return "fullframe_fisheye";
  if (dashed.includes("circular")) return "circular_fisheye";
  if (dashed.includes("fisheye")) return "fullframe_fisheye";
  if (dashed.includes("rect")) return "rectilinear";
  if (dashed.includes("cyl")) return "cylindrical";
  return "spherical";
}

/** Renderer id → dashed editor IPC key (`parse_projection` input). */
export function projectionWireValue(id: ProjectionId): string {
  return id.replace(/_/g, "-");
}
