import type { I18nVars } from "../i18n";
import { k } from "../i18n";
import { appConvertFileSrc, appInvoke } from "../runtime";

type ImageDimensionsResponse = {
  width: number;
  height: number;
};

type EmbeddedMetadataSummaryResponse = {
  format: string;
  image_width: number | null;
  image_height: number | null;
  photosphere_equirect: boolean;
  gps: { lat_deg: number; lon_deg: number; alt_m: number | null } | null;
  heading_deg: number | null;
  pitch_deg: number | null;
  roll_deg: number | null;
};

type DeepZoomManifestV1 = {
  version: number;
  layout: string;
  width: number;
  height: number;
};

export class ViewerI18nError extends Error {
  key: string;
  vars?: Record<string, string | number | boolean | null | undefined>;
  constructor(key: string, vars?: I18nVars) {
    super(key);
    this.key = key;
    this.vars = vars;
  }
}

export function isViewerI18nError(value: unknown): value is ViewerI18nError {
  return (
    !!value &&
    typeof value === "object" &&
    "key" in value &&
    typeof value.key === "string" &&
    "message" in value &&
    typeof value.message === "string"
  );
}

export type ViewerOpenRequest =
  | {
      kind: "scene";
      title: string;
      subtitle_key: string;
      sceneConfig: Record<string, unknown>;
      sceneConfigUrl: string;
    }
  | {
      kind: "tour";
      title: string;
      subtitle_key: string;
      tourConfig: Record<string, unknown>;
      tourConfigUrl: string;
    };

export const STANDALONE_VIEWER_SUPPORTED_INPUTS = [
  k("Single equirect panorama files: .jpg, .jpeg, .tif, .tiff, .png"),
  k("AuraStitch viewer bundles via a folder containing tour.json or config.json"),
  k("Direct viewer/deep-zoom manifest JSON files (tour/config/manifest or schema-compatible JSON)"),
] as const;

export const STANDALONE_VIEWER_LIMITATIONS = [
  k(
    "Embedded heading, pitch, and roll are auto-read from JPEG/TIFF XMP; PNG opens without embedded pano orientation metadata.",
  ),
  k(
    "For the largest panoramas, open an AuraStitch bundle or deep-zoom manifest so tiles stream from disk instead of loading the whole raster at once.",
  ),
  k(
    "Raw panorama files are treated as equirectangular viewer inputs; authoring tours remains part of export/publish workflows.",
  ),
] as const;

const RAW_PANORAMA_EXTENSIONS = new Set([".jpg", ".jpeg", ".png", ".tif", ".tiff"]);

function pathSegments(inputPath: string): string[] {
  return inputPath.split(/[\\/]+/).filter(Boolean);
}

export function pathBasename(inputPath: string): string {
  const segments = pathSegments(inputPath.trim());
  return segments.length > 0 ? segments[segments.length - 1] : inputPath.trim();
}

export function pathDirname(inputPath: string): string {
  const trimmed = inputPath.trim().replace(/[\\/]+$/, "");
  const segments = pathSegments(trimmed);
  if (segments.length <= 1) {
    return "";
  }
  const hasBackslash = trimmed.includes("\\") && !trimmed.includes("/");
  const sep = hasBackslash ? "\\" : "/";
  const prefix = /^[A-Za-z]:$/.test(segments[0])
    ? `${segments[0]}${sep}`
    : trimmed.startsWith(sep)
      ? sep
      : "";
  const body = segments.slice(prefix ? 1 : 0, -1).join(sep);
  return `${prefix}${body}`.replace(/[\\/]+$/, "");
}

export function joinFsPath(base: string, child: string): string {
  const trimmedBase = base.trim().replace(/[\\/]+$/, "");
  if (!trimmedBase) {
    return child;
  }
  const hasBackslash = trimmedBase.includes("\\") && !trimmedBase.includes("/");
  const sep = hasBackslash ? "\\" : "/";
  const childParts = child.split(/[\\/]+/).filter(Boolean);
  return `${trimmedBase}${sep}${childParts.join(sep)}`;
}

function pathExtension(inputPath: string): string {
  const base = pathBasename(inputPath).toLowerCase();
  const idx = base.lastIndexOf(".");
  return idx >= 0 ? base.slice(idx) : "";
}

export function isRawPanoramaPath(inputPath: string): boolean {
  return RAW_PANORAMA_EXTENSIONS.has(pathExtension(inputPath));
}

async function readJsonMaybe(path: string): Promise<Record<string, unknown> | null> {
  const resp = await fetch(appConvertFileSrc(path), { cache: "no-store" }).catch(() => null);
  if (!resp || resp.status === 404) {
    return null;
  }
  if (!resp.ok) {
    throw new ViewerI18nError(k("Failed to open {file} ({status})"), {
      file: pathBasename(path),
      status: resp.status,
    });
  }
  return (await resp.json()) as Record<string, unknown>;
}

function buildSceneTitle(path: string): string {
  const base = pathBasename(path);
  return base || "AuraStitch Viewer";
}

function buildDeepZoomSceneConfig(path: string, manifest: DeepZoomManifestV1): ViewerOpenRequest {
  return {
    kind: "scene",
    title: buildSceneTitle(pathDirname(path) || path),
    subtitle_key: k("Deep-zoom tile pyramid"),
    sceneConfigUrl: appConvertFileSrc(path),
    sceneConfig: {
      version: 2,
      mode: "equirect",
      width: manifest.width,
      height: manifest.height,
      deep_zoom_manifest: appConvertFileSrc(path),
      assets: {},
      metadata: {},
      scene: {
        id: "scene",
        title: buildSceneTitle(pathDirname(path) || path),
      },
    },
  };
}

async function buildRawPanoramaSceneConfig(path: string): Promise<ViewerOpenRequest> {
  const meta = await appInvoke<EmbeddedMetadataSummaryResponse>("image_embedded_metadata_summary", {
    path,
  });
  const dims: ImageDimensionsResponse = {
    width: Number(meta.image_width ?? 0),
    height: Number(meta.image_height ?? 0),
  };
  const title = buildSceneTitle(path);
  const assetUrl = appConvertFileSrc(path);
  return {
    kind: "scene",
    title,
    subtitle_key: k("Local equirect panorama"),
    sceneConfigUrl: assetUrl,
    sceneConfig: {
      version: 2,
      mode: "equirect",
      width: dims.width,
      height: dims.height,
      assets: { equirect: assetUrl },
      metadata: {
        ...(meta.gps ? { gps: meta.gps } : {}),
        ...(typeof meta.heading_deg === "number" ? { heading_deg: meta.heading_deg } : {}),
        ...(typeof meta.pitch_deg === "number" ? { pitch_deg: meta.pitch_deg } : {}),
        ...(typeof meta.roll_deg === "number" ? { roll_deg: meta.roll_deg } : {}),
      },
      scene: {
        id: "scene",
        title,
      },
    },
  };
}

async function buildDirectoryConfig(path: string): Promise<ViewerOpenRequest | null> {
  const tourPath = joinFsPath(path, "tour.json");
  const tour = await readJsonMaybe(tourPath);
  if (tour) {
    return {
      kind: "tour",
      title: buildSceneTitle(path),
      subtitle_key: k("AuraStitch tour bundle"),
      tourConfig: tour,
      tourConfigUrl: appConvertFileSrc(tourPath),
    };
  }

  const configPath = joinFsPath(path, "config.json");
  const config = await readJsonMaybe(configPath);
  if (config) {
    return {
      kind: "scene",
      title: buildSceneTitle(path),
      subtitle_key: k("AuraStitch viewer bundle"),
      sceneConfig: config,
      sceneConfigUrl: appConvertFileSrc(configPath),
    };
  }

  return null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function isDeepZoomManifest(value: Record<string, unknown>): value is DeepZoomManifestV1 {
  return (
    value.version === 1 &&
    value.layout === "aurastitch-deepzoom-v1" &&
    typeof value.width === "number" &&
    Number.isFinite(value.width) &&
    typeof value.height === "number" &&
    Number.isFinite(value.height)
  );
}

function isTourConfig(value: Record<string, unknown>): boolean {
  if (value.version !== 1 || !Array.isArray(value.scenes)) {
    return false;
  }
  return value.scenes.some((scene) => {
    if (!isRecord(scene)) {
      return false;
    }
    return typeof scene.id === "string" && typeof scene.config === "string";
  });
}

function isSceneConfig(value: Record<string, unknown>): boolean {
  if (value.version !== 1 && value.version !== 2) {
    return false;
  }
  if (typeof value.mode === "string" || typeof value.deep_zoom_manifest === "string") {
    return true;
  }
  const assets = isRecord(value.assets) ? value.assets : null;
  return !!assets && (typeof assets.equirect === "string" || isRecord(assets.cubemap));
}

async function resolveJsonViewerRequest(path: string): Promise<ViewerOpenRequest | null> {
  const json = await readJsonMaybe(path);
  if (!json) {
    return null;
  }
  if (isDeepZoomManifest(json)) {
    return buildDeepZoomSceneConfig(path, json);
  }
  if (isTourConfig(json)) {
    return {
      kind: "tour",
      title: buildSceneTitle(pathDirname(path) || path),
      subtitle_key: k("AuraStitch tour manifest"),
      tourConfig: json,
      tourConfigUrl: appConvertFileSrc(path),
    };
  }
  if (isSceneConfig(json)) {
    return {
      kind: "scene",
      title: buildSceneTitle(pathDirname(path) || path),
      subtitle_key: k("AuraStitch viewer manifest"),
      sceneConfig: json,
      sceneConfigUrl: appConvertFileSrc(path),
    };
  }
  return null;
}

export async function resolveViewerOpenRequest(inputPath: string): Promise<ViewerOpenRequest> {
  const trimmedPath = inputPath.trim();
  if (!trimmedPath) {
    throw new ViewerI18nError(
      k("Choose a panorama, viewer bundle, or deep-zoom manifest to open."),
    );
  }

  const base = pathBasename(trimmedPath).toLowerCase();
  if (base.endsWith(".json")) {
    const request = await resolveJsonViewerRequest(trimmedPath);
    if (request) {
      return request;
    }
  }

  if (isRawPanoramaPath(trimmedPath)) {
    return buildRawPanoramaSceneConfig(trimmedPath);
  }

  const directoryConfig = await buildDirectoryConfig(trimmedPath);
  if (directoryConfig) {
    return directoryConfig;
  }

  throw new ViewerI18nError(
    k(
      "{file} is not a supported standalone viewer input. Open a .jpg/.jpeg/.tif/.tiff/.png panorama, an AuraStitch viewer bundle folder, or a viewer/deep-zoom manifest JSON file.",
    ),
    { file: pathBasename(trimmedPath) || trimmedPath },
  );
}
