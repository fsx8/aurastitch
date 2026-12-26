import type { I18nVars } from "../../../i18n";
import { appInvoke } from "../../../app/runtime";
import React from "react";
import type { DialogApi } from "../../../components/dialogs/useDialogs";
import { clamp01 } from "../../../lib/tabShared";
import type {
  AnnotationDocumentV1,
  AnnotationLayerV1,
  AnnotationV1,
  ProjectStateResponse,
  RectF32V1,
} from "../../../app/types";
import { ensureDefaultLayer, normalizeDoc, uniqStrings } from "./annotationDoc";
import { requestTextBlock } from "./requestTextBlock";

export function useAnnotationActions(args: {
  tr: (key: string, vars?: I18nVars) => string;
  dialogs: DialogApi;
  annotations: AnnotationDocumentV1;
  onUpdateState: (state: ProjectStateResponse) => void;
}) {
  const [activeAnnotationLayerId, setActiveAnnotationLayerId] =
    React.useState<string>("layer0");
  const annotationDoc = React.useMemo(
    () => ensureDefaultLayer(normalizeDoc(args.annotations)),
    [args.annotations]
  );

  async function setAnnotations(next: AnnotationDocumentV1) {
    const state = await appInvoke<ProjectStateResponse>("project_set_annotations", {
      annotations: next,
    });
    args.onUpdateState(state);
  }

  function ensureActiveLayer(doc: AnnotationDocumentV1): AnnotationDocumentV1 {
    const ensured = ensureDefaultLayer(doc);
    if (ensured.layers.some((layer) => layer.id === activeAnnotationLayerId)) {
      return ensured;
    }
    const nextId = ensured.layers[0]?.id ?? "layer0";
    if (nextId !== activeAnnotationLayerId) setActiveAnnotationLayerId(nextId);
    return ensured;
  }

  async function addMarkerAt(u: number, v: number) {
    const doc = ensureActiveLayer(normalizeDoc(args.annotations));
    const layer = doc.layers.find((l) => l.id === activeAnnotationLayerId) ?? doc.layers[0];
    if (layer.locked) return;

    const annotation: AnnotationV1 = {
      id: crypto.randomUUID(),
      label: "",
      geometry: {
        type: "marker",
        space: "output_uv",
        anchor: [clamp01(u), clamp01(v)],
      },
      style: { stroke_px: 2, color_rgba: [255, 184, 0, 255], fill_rgba: [255, 184, 0, 64] },
    };
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((l) =>
        l.id === layer.id ? { ...l, annotations: [...l.annotations, annotation] } : l
      ),
    };
    await setAnnotations(next);
  }

  async function addNoteAt(u: number, v: number) {
    const text = await requestTextBlock(args.dialogs, {
      title: args.tr("Add note"),
      label: args.tr("Note text"),
      placeholder: args.tr("Type a short note..."),
      validate: (value) => (!value.trim() ? args.tr("Note text is required") : null),
      confirmText: args.tr("Add"),
    });
    if (!text || !text.trim()) return;

    const doc = ensureActiveLayer(normalizeDoc(args.annotations));
    const layer = doc.layers.find((l) => l.id === activeAnnotationLayerId) ?? doc.layers[0];
    if (layer.locked) return;

    const annotation: AnnotationV1 = {
      id: crypto.randomUUID(),
      label: "",
      geometry: {
        type: "note",
        space: "output_uv",
        anchor: [clamp01(u), clamp01(v)],
        text: text.trim(),
      },
      style: { stroke_px: 2, color_rgba: [0, 92, 160, 255], fill_rgba: [0, 92, 160, 64] },
    };
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((l) =>
        l.id === layer.id ? { ...l, annotations: [...l.annotations, annotation] } : l
      ),
    };
    await setAnnotations(next);
  }

  async function addRectAt(rect: RectF32V1) {
    const doc = ensureActiveLayer(normalizeDoc(args.annotations));
    const layer = doc.layers.find((l) => l.id === activeAnnotationLayerId) ?? doc.layers[0];
    if (layer.locked) return;

    const annotation: AnnotationV1 = {
      id: crypto.randomUUID(),
      label: "",
      geometry: { type: "rect", space: "output_uv", rect },
      style: { stroke_px: 2, color_rgba: [206, 84, 0, 255], fill_rgba: [206, 84, 0, 40] },
    };
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((l) =>
        l.id === layer.id ? { ...l, annotations: [...l.annotations, annotation] } : l
      ),
    };
    await setAnnotations(next);
  }

  async function deleteAnnotation(id: string) {
    const doc = normalizeDoc(args.annotations);
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((layer) => ({
        ...layer,
        annotations: layer.annotations.filter((annotation) => annotation.id !== id),
      })),
      deleted_annotation_ids: uniqStrings([...(doc.deleted_annotation_ids ?? []), id]),
    };
    await setAnnotations(next);
  }

  async function addAnnotationLayer() {
    const doc = ensureDefaultLayer(normalizeDoc(args.annotations));
    const id = `layer_${crypto.randomUUID()}`;
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: [
        ...doc.layers,
        { id, name: "Layer", visible: true, locked: false, annotations: [] },
      ],
    };
    await setAnnotations(next);
    setActiveAnnotationLayerId(id);
  }

  async function updateAnnotationLayer(layerId: string, patch: Partial<AnnotationLayerV1>) {
    const doc = ensureDefaultLayer(normalizeDoc(args.annotations));
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((layer) =>
        layer.id === layerId ? { ...layer, ...patch } : layer
      ),
    };
    await setAnnotations(next);
  }

  async function deleteAnnotationLayer(layerId: string) {
    const doc = ensureDefaultLayer(normalizeDoc(args.annotations));
    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.filter((layer) => layer.id !== layerId),
      deleted_layer_ids: uniqStrings([...(doc.deleted_layer_ids ?? []), layerId]),
    };
    await setAnnotations(next);
    if (activeAnnotationLayerId === layerId) {
      setActiveAnnotationLayerId(next.layers[0]?.id ?? "layer0");
    }
  }

  async function editNote(id: string) {
    const doc = normalizeDoc(args.annotations);
    let currentText: string | null = null;
    for (const layer of doc.layers) {
      for (const annotation of layer.annotations) {
        if (annotation.id === id && annotation.geometry.type === "note") {
          currentText = annotation.geometry.text;
        }
      }
    }
    if (currentText === null) return;

    const nextText = await requestTextBlock(args.dialogs, {
      title: args.tr("Edit note"),
      label: args.tr("Note text"),
      initialValue: currentText,
      validate: (value) => (!value.trim() ? args.tr("Note text is required") : null),
      confirmText: args.tr("Save"),
    });
    if (!nextText || !nextText.trim()) return;

    const next: AnnotationDocumentV1 = {
      ...doc,
      layers: doc.layers.map((layer) => ({
        ...layer,
        annotations: layer.annotations.map((annotation) =>
          annotation.id === id && annotation.geometry.type === "note"
            ? {
                ...annotation,
                geometry: { ...annotation.geometry, text: nextText.trim() },
              }
            : annotation
        ),
      })),
    };
    await setAnnotations(next);
  }

  return {
    annotationDoc,
    activeAnnotationLayerId,
    setActiveAnnotationLayerId,
    addMarkerAt,
    addNoteAt,
    addRectAt,
    deleteAnnotation,
    addAnnotationLayer,
    updateAnnotationLayer,
    deleteAnnotationLayer,
    editNote,
  };
}
