import React from "react";
import { useSerializedDependency } from "../../../app/hooks/useSerializedDependency";
import { useAppStore } from "../../../app/store";
import type { ProjectRigV1, ProjectStateResponse, StereoSettingsV1 } from "../../../app/types";
import { useDialogs } from "../../../components/dialogs/useDialogs";
import { useTr } from "../../../i18n";
import { RigStereoPanel } from "./RigStereoPanel";

/** Rig and stereo with their unsaved drafts; each part has its own Save. */
export function RigStereoEditor({ state }: { state: ProjectStateResponse }) {
  const tr = useTr();
  const dialogs = useDialogs();
  const selectedImageIds = useAppStore((store) => store.selectedImageIds);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const { project } = state;

  // Rig/stereo drafts — same shape as the Source Images disclosure that this
  // extras section rehosts (content unchanged, IPC unchanged).
  const rigKey = useSerializedDependency(project.rig ?? null);
  const stereoKey = useSerializedDependency(project.stereo ?? null);
  const [rigDraft, setRigDraft] = React.useState<ProjectRigV1 | null>(project.rig ?? null);
  const [stereoDraft, setStereoDraft] = React.useState<StereoSettingsV1 | null>(
    project.stereo ?? null,
  );
  const [rigInstanceIndex, setRigInstanceIndex] = React.useState(0);

  React.useEffect(() => {
    setRigDraft(project.rig ?? null);
    setRigInstanceIndex(0);
  }, [project.rig, rigKey]);
  React.useEffect(() => {
    setStereoDraft(project.stereo ?? null);
  }, [project.stereo, stereoKey]);

  const requestSingleField = React.useCallback(
    async (opts: { title: string; label: string; initialValue?: string; confirmText?: string }) => {
      const values = await dialogs.form({
        title: opts.title,
        confirmText: opts.confirmText,
        fields: [
          {
            id: "value",
            label: opts.label,
            type: "text",
            initialValue: opts.initialValue ?? "",
          },
        ],
      });
      return values ? (values.value ?? "") : null;
    },
    [dialogs],
  );

  return (
    <RigStereoPanel
      state={state}
      selectedImageIds={selectedImageIds}
      rigDraft={rigDraft}
      setRigDraft={setRigDraft}
      rigInstanceIndex={rigInstanceIndex}
      setRigInstanceIndex={setRigInstanceIndex}
      stereoDraft={stereoDraft}
      setStereoDraft={setStereoDraft}
      requestSingleField={requestSingleField}
      onError={setError}
      onUpdateState={applyProjectState}
      tr={tr}
    />
  );
}
