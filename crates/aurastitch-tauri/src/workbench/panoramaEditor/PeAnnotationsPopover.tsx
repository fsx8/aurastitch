/**
 * Annotations rehost inside the PE: the annotation tool group +
 * layers list, mounted from the retired refine-inspector annotations section.
 * The document actions ride the existing `project_set_annotations` IPC via
 * the shared `useAnnotationActions` hook.
 */

import React from "react";
import type { ProjectStateResponse } from "../../app/types";
import { useDialogs } from "../../components/dialogs/useDialogs";
import { useTr } from "../../i18n";
import { EditorAnnotationsPanel } from "./annotations/EditorAnnotationsPanel";
import type { EditorAnnotationTool } from "./annotations/types";
import { useAnnotationActions } from "./annotations/useAnnotationActions";

export function AnnotationsPopover(props: {
  projectState: ProjectStateResponse;
  onApplyState: (state: ProjectStateResponse) => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const dialogs = useDialogs();
  const [tool, setTool] = React.useState<EditorAnnotationTool>("off");
  const annotations = props.projectState.project.editor_ui.annotations;
  const actions = useAnnotationActions({
    tr,
    dialogs,
    annotations: annotations ?? { version: 1, layers: [] },
    onUpdateState: props.onApplyState,
  });

  return (
    <div className="pe-popover pe-popover-wide" data-testid="pe-annotations-popover">
      <div className="pe-field-row">
        <span className="pe-field-label">{tr("Annotations")}</span>
        <button type="button" className="pt-collapse-btn" onClick={props.onClose}>
          {tr("Close")}
        </button>
      </div>
      <EditorAnnotationsPanel
        simpleMode={false}
        annotationTool={tool}
        onSetAnnotationTool={setTool}
        doc={actions.annotationDoc}
        activeLayerId={actions.activeAnnotationLayerId}
        onSetActiveLayerId={actions.setActiveAnnotationLayerId}
        onAddLayer={actions.addAnnotationLayer}
        onUpdateLayer={actions.updateAnnotationLayer}
        onDeleteLayer={actions.deleteAnnotationLayer}
        onEditNote={actions.editNote}
        onDeleteAnnotation={actions.deleteAnnotation}
      />
    </div>
  );
}
