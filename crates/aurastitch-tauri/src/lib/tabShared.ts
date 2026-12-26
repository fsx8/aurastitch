import type { ProjectImageV1, ResponseCurveSelectionV1 } from "../app/types";

export type ProjectionUiKey =
  | "equirectangular"
  | "cylindrical"
  | "mercator"
  | "transverse-equirectangular"
  | "transverse-cylindrical"
  | "transverse-mercator"
  | "rectilinear"
  | "circular-fisheye"
  | "fullframe-fisheye"
  | "vedutismo"
  | "transverse-vedutismo"
  | "stereographic"
  | "stereographic-down";

export function fileName(path: string) {
  const parts = path.split(/[/\\\\]/g);
  return parts[parts.length - 1] || path;
}

export function projectionUiValue(projection: string): ProjectionUiKey {
  const value = (projection || "").toLowerCase();
  const hasTransverse = value.includes("transverse");
  if (hasTransverse && value.includes("vedut")) return "transverse-vedutismo";
  if (hasTransverse && value.includes("merc")) return "transverse-mercator";
  if (hasTransverse && (value.includes("spherical") || value.includes("equirect")))
    return "transverse-equirectangular";
  if (hasTransverse && value.includes("cyl")) return "transverse-cylindrical";
  if (value.includes("stereographic") && (value.includes("down") || value.includes("nadir")))
    return "stereographic-down";
  if (value.includes("stereographic")) return "stereographic";
  if (value.includes("vedut")) return "vedutismo";
  if (value.includes("merc")) return "mercator";
  if (value.includes("fullframe") || value.includes("full-frame")) return "fullframe-fisheye";
  if (value.includes("circular")) return "circular-fisheye";
  if (value.includes("fisheye")) return "fullframe-fisheye";
  if (value.includes("rect")) return "rectilinear";
  if (value.includes("cyl")) return "cylindrical";
  return "equirectangular";
}

export function clamp01(value: number) {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(1, value));
}

export function responseCurveSelectionMode(
  selection: ResponseCurveSelectionV1 | null | undefined,
): "auto" | "linear" | "explicit" {
  if (!selection || selection === "auto") return "auto";
  if (selection === "linear") return "linear";
  if ("explicit" in selection) return "explicit";
  return "auto";
}

export function responseCurveSelectionAssetId(
  selection: ResponseCurveSelectionV1 | null | undefined,
): string | null {
  if (selection && typeof selection === "object" && "explicit" in selection)
    return selection.explicit.asset_id;
  return null;
}

export function normalizedCameraModelKeyForImage(image: ProjectImageV1): string | null {
  const make =
    image.camera_metadata_override?.camera_make ??
    image.exif?.make_name ??
    image.source_metadata?.make_name ??
    null;
  const model =
    image.camera_metadata_override?.camera_model ??
    image.exif?.model_name ??
    image.source_metadata?.model_name ??
    null;
  const parts = [make, model]
    .map((value) => (value ?? "").trim().toLowerCase())
    .filter((value) => value.length > 0);
  return parts.length > 0 ? parts.join("::") : null;
}
