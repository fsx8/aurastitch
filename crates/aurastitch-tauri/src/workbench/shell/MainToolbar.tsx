import type { I18nVars } from "../../i18n";
import {
  ToolbarHelpIcon,
  ToolbarNewIcon,
  ToolbarOpenExternalIcon,
  ToolbarOpenIcon,
  ToolbarPanoramaEditorIcon,
  ToolbarRedoIcon,
  ToolbarRerunPlayIcon,
  ToolbarRerunRewindIcon,
  ToolbarSaveAsIcon,
  ToolbarSaveIcon,
  ToolbarSettingsIcon,
  ToolbarUndoIcon,
  ToolbarViewListIcon,
  ToolbarViewThumbsIcon,
  ToolbarZoomInIcon,
  ToolbarZoomOutIcon,
} from "../icons";
import {
  PtToolbar,
  PtToolbarButton,
  PtToolbarSeparator,
  PtToolbarSpacer,
} from "../widgets/PtToolbar";

/**
 * Main-window toolbar: one compact
 * ~28px row, icon order fixed. Every button routes through the command
 * system; unbacked affordances render disabled with the reason as the
 * tooltip.
 */
export function MainToolbar(props: {
  tr: (key: string, vars?: I18nVars) => string;
  enabled: Record<string, boolean>;
  sourceImagesView: "list" | "thumbnails";
  panoramaEditorOpen: boolean;
  onRun: (commandId: string) => void;
}) {
  const tr = props.tr;
  const on = (id: string) => props.enabled[id] !== false;

  return (
    <PtToolbar>
      <PtToolbarButton
        glyph={ToolbarNewIcon}
        label={tr("New Project")}
        onClick={() => props.onRun("project.new")}
        disabled={!on("project.new")}
      />
      <PtToolbarButton
        glyph={ToolbarOpenIcon}
        label={tr("Open Project...")}
        onClick={() => props.onRun("project.open")}
        disabled={!on("project.open")}
      />
      <PtToolbarButton
        glyph={ToolbarSaveIcon}
        label={tr("Save Project")}
        onClick={() => props.onRun("project.save")}
        disabled={!on("project.save")}
      />
      <PtToolbarButton
        glyph={ToolbarSaveAsIcon}
        label={tr("Save Project As...")}
        onClick={() => props.onRun("project.save_as")}
        disabled={!on("project.save_as")}
      />
      <PtToolbarSeparator />
      <PtToolbarButton
        glyph={ToolbarUndoIcon}
        label={tr("Undo")}
        onClick={() => props.onRun("edit.undo")}
        disabled={!on("edit.undo")}
      />
      <PtToolbarButton
        glyph={ToolbarRedoIcon}
        label={tr("Redo")}
        onClick={() => props.onRun("edit.redo")}
        disabled={!on("edit.redo")}
      />
      <PtToolbarSeparator />
      <PtToolbarButton
        glyph={ToolbarSettingsIcon}
        label={tr("Project Settings")}
        onClick={() => props.onRun("nav.tab.project_settings")}
        disabled={!on("nav.tab.project_settings")}
      />
      <PtToolbarSeparator />
      <PtToolbarButton
        glyph={ToolbarZoomOutIcon}
        label={tr("Zoom Out")}
        onClick={() => props.onRun("view.zoom_out")}
        disabled={!on("view.zoom_out")}
      />
      <PtToolbarButton
        glyph={ToolbarZoomInIcon}
        label={tr("Zoom In")}
        onClick={() => props.onRun("view.zoom_in")}
        disabled={!on("view.zoom_in")}
      />
      <PtToolbarButton
        glyph={ToolbarRerunRewindIcon}
        label={tr("Reset alignment")}
        onClick={() => props.onRun("project.reset_alignment")}
        disabled={!on("project.reset_alignment")}
      />
      <PtToolbarButton
        glyph={ToolbarRerunPlayIcon}
        label={tr("Align Project")}
        onClick={() => props.onRun("workflow.align")}
        disabled={!on("workflow.align")}
      />
      <PtToolbarSeparator />
      <PtToolbarButton
        glyph={ToolbarPanoramaEditorIcon}
        label={tr("Panorama Editor")}
        active={props.panoramaEditorOpen}
        onClick={() => props.onRun("windows.panorama_editor")}
        disabled={!on("windows.panorama_editor")}
      />
      <PtToolbarButton
        glyph={ToolbarViewThumbsIcon}
        label={tr("Thumbnail view")}
        title={tr("Show source images as large thumbnails.")}
        active={props.sourceImagesView === "thumbnails"}
        onClick={() => props.onRun("view.source_images_thumbnails")}
        disabled={!on("view.source_images_thumbnails")}
      />
      <PtToolbarButton
        glyph={ToolbarViewListIcon}
        label={tr("List view")}
        title={tr("Show source images as a table.")}
        active={props.sourceImagesView !== "thumbnails"}
        onClick={() => props.onRun("view.source_images_list")}
        disabled={!on("view.source_images_list")}
      />
      <PtToolbarButton
        glyph={ToolbarOpenExternalIcon}
        label={tr("Open Output in Default Application")}
        onClick={() => props.onRun("view.open_external")}
        disabled={!on("view.open_external")}
      />
      <PtToolbarSpacer />
      <PtToolbarButton
        glyph={ToolbarHelpIcon}
        label={tr("Help for current workspace")}
        onClick={() => props.onRun("help.for_tab")}
      />
    </PtToolbar>
  );
}
