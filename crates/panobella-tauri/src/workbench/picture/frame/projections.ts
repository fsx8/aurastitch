import { k } from "../../../i18n";
import type { ProjectionId } from "../../renderer/math/projections";

/** Projections with a picture of their own in the column. */
export const MAIN_PROJECTIONS: ReadonlyArray<{ id: ProjectionId; label: string }> = [
  { id: "rectilinear", label: k("Flat") },
  { id: "vedutismo", label: k("Vedutismo") },
  { id: "cylindrical", label: k("Cylinder") },
  { id: "spherical", label: k("Sphere") },
];

export const OTHER_PROJECTIONS: ReadonlyArray<{ id: ProjectionId; label: string }> = [
  { id: "mercator", label: k("Mercator") },
  { id: "stereographic_down", label: k("Little planet") },
  { id: "stereographic", label: k("Stereographic") },
  { id: "circular_fisheye", label: k("Round fisheye") },
  { id: "fullframe_fisheye", label: k("Full-frame fisheye") },
  { id: "transverse_equirectangular", label: k("Sphere, upright") },
  { id: "transverse_cylindrical", label: k("Cylinder, upright") },
  { id: "transverse_mercator", label: k("Mercator, upright") },
  { id: "transverse_vedutismo", label: k("Vedutismo, upright") },
];

/** The project field behind the Compression slider, for the projections that
 * have one worth showing. */
export const COMPRESSION: Partial<
  Record<ProjectionId, "mercator_compression" | "vedutismo_compression">
> = {
  mercator: "mercator_compression",
  transverse_mercator: "mercator_compression",
  vedutismo: "vedutismo_compression",
  transverse_vedutismo: "vedutismo_compression",
};
