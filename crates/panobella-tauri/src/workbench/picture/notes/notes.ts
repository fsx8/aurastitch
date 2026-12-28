/** Notes in the project (`editor_ui.annotations`): a pin or a box, with text
 * or without. */

import type { AnnotationDocumentV1, AnnotationV1, RectF32V1 } from "../../../app/types";
import {
  ensureDefaultLayer,
  normalizeDoc,
  uniqStrings,
} from "../../panoramaEditor/annotations/annotationDoc";

export type Place = { at: [number, number] } | { box: RectF32V1 };
export type Note = { id: string; text: string; place: Place; locked: boolean };

type Doc = AnnotationDocumentV1 | null | undefined;

const YELLOW = { stroke_px: 2, color_rgba: [255, 184, 0, 255], fill_rgba: [255, 184, 0, 64] };

/** The visible notes that have a place in the panorama. */
export function notesOf(doc: Doc): Note[] {
  return normalizeDoc(doc ?? undefined).layers.flatMap((layer) =>
    layer.visible === false
      ? []
      : layer.annotations.flatMap(({ id, label, geometry }): Note[] => {
          if (geometry.space !== "output_uv") return [];
          const base = { id, locked: layer.locked === true, text: label ?? "" };
          switch (geometry.type) {
            case "note":
              return [{ ...base, text: geometry.text, place: { at: geometry.anchor } }];
            case "marker":
              return [{ ...base, place: { at: geometry.anchor } }];
            case "rect":
              return [{ ...base, place: { box: geometry.rect } }];
            default:
              return [];
          }
        }),
  );
}

function annotationOf(id: string, place: Place, text: string): AnnotationV1 {
  const style = YELLOW as AnnotationV1["style"];
  const space = "output_uv" as const;
  if ("box" in place) {
    return { id, label: text, geometry: { type: "rect", space, rect: place.box }, style };
  }
  return text
    ? { id, label: "", geometry: { type: "note", space, anchor: place.at, text }, style }
    : { id, label: "", geometry: { type: "marker", space, anchor: place.at }, style };
}

export function withNote(doc: Doc, id: string, place: Place, text: string): AnnotationDocumentV1 {
  const start = ensureDefaultLayer(normalizeDoc(doc ?? undefined));
  const words = text.trim();
  const known = start.layers.some((layer) => layer.annotations.some((note) => note.id === id));
  if (known) {
    return {
      ...start,
      layers: start.layers.map((layer) => ({
        ...layer,
        annotations: layer.annotations.map((note) =>
          note.id === id
            ? { ...annotationOf(id, place, words), style: note.style ?? undefined }
            : note,
        ),
      })),
    };
  }
  const free = start.layers.find((layer) => !layer.locked && layer.visible !== false);
  const layers = free
    ? start.layers
    : [...start.layers, { id: `layer_${id}`, name: "", annotations: [] as AnnotationV1[] }];
  const target = free?.id ?? `layer_${id}`;
  return {
    ...start,
    layers: layers.map((layer) =>
      layer.id === target
        ? { ...layer, annotations: [...layer.annotations, annotationOf(id, place, words)] }
        : layer,
    ),
  };
}

export function withoutNote(doc: Doc, id: string): AnnotationDocumentV1 {
  const start = normalizeDoc(doc ?? undefined);
  return {
    ...start,
    layers: start.layers.map((layer) => ({
      ...layer,
      annotations: layer.annotations.filter((note) => note.id !== id),
    })),
    deleted_annotation_ids: uniqStrings([...(start.deleted_annotation_ids ?? []), id]),
  };
}
