import type { AnnotationDocumentV1 } from "../../../app/types";

export function defaultAnnotationsDoc(): AnnotationDocumentV1 {
  return { version: 1, layers: [], deleted_annotation_ids: [], deleted_layer_ids: [] };
}

export function normalizeDoc(doc: AnnotationDocumentV1 | undefined): AnnotationDocumentV1 {
  const value = doc ?? defaultAnnotationsDoc();
  return {
    version: value.version ?? 1,
    layers: Array.isArray(value.layers) ? value.layers : [],
    deleted_annotation_ids: value.deleted_annotation_ids ?? [],
    deleted_layer_ids: value.deleted_layer_ids ?? [],
  };
}

export function ensureDefaultLayer(doc: AnnotationDocumentV1): AnnotationDocumentV1 {
  if (doc.layers.length > 0) return doc;
  return {
    ...doc,
    layers: [{ id: "layer0", name: "Annotations", visible: true, locked: false, annotations: [] }],
  };
}

export function uniqStrings(values: string[]) {
  const unique = new Set<string>();
  for (const value of values) {
    if (!value) continue;
    unique.add(value);
  }
  return Array.from(unique.values());
}
