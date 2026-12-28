export type EditorPreviewState = {
  url: string;
  width: number;
  height: number;
  warnings: string[];
};

export type EditorDetailState = {
  url: string;
  width: number;
  height: number;
  visible_source_ids: number[];
  selected_source_id: number | null;
};

export type EditorAnnotationTool = "off" | "marker" | "note" | "rect";
export type EditorInteractionMode = "view" | "crop";
