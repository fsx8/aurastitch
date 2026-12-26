import React from "react";
import type { AnnotationDocumentV1, AnnotationLayerV1 } from "../../../app/types/editor";
import type { EditorAnnotationTool } from "./types";

export function EditorAnnotationsPanel(props: {
  simpleMode: boolean;
  annotationTool: EditorAnnotationTool;
  onSetAnnotationTool: (tool: EditorAnnotationTool) => void;
  doc: AnnotationDocumentV1;
  activeLayerId: string;
  onSetActiveLayerId: (id: string) => void;
  onAddLayer: () => Promise<void>;
  onUpdateLayer: (layerId: string, patch: Partial<AnnotationLayerV1>) => Promise<void>;
  onDeleteLayer: (layerId: string, layerName: string) => Promise<void>;
  onEditNote: (annotationId: string) => Promise<void>;
  onDeleteAnnotation: (annotationId: string) => Promise<void>;
}) {
  if (props.simpleMode) return null;

  return (
    <div className="mt-2.5 rounded-box border border-base-300 p-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <div className="mr-1.5 text-xs text-base-content/70">Annotations</div>
        <button
          aria-label="ann-tool-off"
          onClick={() => props.onSetAnnotationTool("off")}
          disabled={props.annotationTool === "off"}
        >
          Off
        </button>
        <button
          aria-label="ann-tool-marker"
          onClick={() => props.onSetAnnotationTool("marker")}
          disabled={props.annotationTool === "marker"}
        >
          Marker
        </button>
        <button
          aria-label="ann-tool-note"
          onClick={() => props.onSetAnnotationTool("note")}
          disabled={props.annotationTool === "note"}
        >
          Note
        </button>
        <button
          aria-label="ann-tool-rect"
          onClick={() => props.onSetAnnotationTool("rect")}
          disabled={props.annotationTool === "rect"}
        >
          Box
        </button>
        <div className="text-[11px] text-base-content/55">
          {props.annotationTool === "off"
            ? "(click opens Detail Viewer; drag crops)"
            : props.annotationTool === "rect"
              ? "(drag on preview to add box)"
              : "(click on preview to place)"}
        </div>
      </div>

      <div className="mt-2.5 flex flex-col gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <label className="text-xs text-base-content/70">
            Active layer
            <select
              aria-label="ann-active-layer"
              className="ml-2"
              value={props.activeLayerId}
              onChange={(event) => props.onSetActiveLayerId(event.target.value)}
            >
              {props.doc.layers.map((layer) => (
                <option key={layer.id} value={layer.id}>
                  {(layer.name || layer.id).slice(0, 32)}
                </option>
              ))}
            </select>
          </label>
          <button
            aria-label="ann-add-layer"
            onClick={() => {
              void props.onAddLayer();
            }}
          >
            Add layer
          </button>
          <div className="text-[11px] text-base-content/55">
            Deletions are recorded as tombstones for safe merges.
          </div>
        </div>

        <div className="flex flex-col gap-2">
          {props.doc.layers.map((layer) => (
            <div key={layer.id} className="rounded-box border border-base-300 p-2">
              <div className="flex flex-wrap items-center gap-2">
                <button
                  aria-label={`ann-layer-select-${layer.id}`}
                  onClick={() => props.onSetActiveLayerId(layer.id)}
                  disabled={props.activeLayerId === layer.id}
                >
                  Select
                </button>
                <label className="flex items-center gap-1.5 text-xs text-base-content/70">
                  <input
                    aria-label={`ann-layer-visible-${layer.id}`}
                    type="checkbox"
                    checked={layer.visible ?? true}
                    onChange={(event) => {
                      void props.onUpdateLayer(layer.id, { visible: event.target.checked });
                    }}
                  />
                  Visible
                </label>
                <label className="flex items-center gap-1.5 text-xs text-base-content/70">
                  <input
                    aria-label={`ann-layer-locked-${layer.id}`}
                    type="checkbox"
                    checked={layer.locked ?? false}
                    onChange={(event) => {
                      void props.onUpdateLayer(layer.id, { locked: event.target.checked });
                    }}
                  />
                  Locked
                </label>
                <input
                  aria-label={`ann-layer-name-${layer.id}`}
                  className="min-w-35 flex-1"
                  type="text"
                  value={layer.name ?? ""}
                  placeholder={layer.id}
                  onChange={(event) => {
                    void props.onUpdateLayer(layer.id, { name: event.target.value });
                  }}
                />
                <button
                  aria-label={`ann-layer-delete-${layer.id}`}
                  onClick={() => {
                    void props.onDeleteLayer(layer.id, String(layer.name || layer.id));
                  }}
                  disabled={props.doc.layers.length <= 1}
                >
                  Delete layer
                </button>
              </div>

              <div className="mt-2">
                {layer.annotations.length === 0 ? (
                  <div className="text-xs text-base-content/50">(empty)</div>
                ) : (
                  <div className="flex flex-col gap-1.5">
                    {layer.annotations.map((annotation) => (
                      <div key={annotation.id} className="flex items-center gap-2">
                        <div className="font-mono text-[11px] text-base-content/70">
                          {annotation.id.slice(0, 8)}
                        </div>
                        <div className="flex-1 text-xs text-base-content/80">
                          {annotation.geometry.type === "note"
                            ? `Note: ${annotation.geometry.text}`
                            : annotation.geometry.type}
                        </div>
                        {annotation.geometry.type === "note" ? (
                          <button
                            aria-label={`ann-edit-${annotation.id}`}
                            onClick={() => {
                              void props.onEditNote(annotation.id);
                            }}
                          >
                            Edit
                          </button>
                        ) : null}
                        <button
                          aria-label={`ann-del-${annotation.id}`}
                          onClick={() => {
                            void props.onDeleteAnnotation(annotation.id);
                          }}
                          disabled={layer.locked ?? false}
                        >
                          Delete
                        </button>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
