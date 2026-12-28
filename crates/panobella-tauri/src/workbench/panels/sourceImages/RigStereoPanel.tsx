import React from "react";
import { appInvoke } from "../../../app/runtime";
import type {
  ProjectRigV1,
  ProjectStateResponse,
  RigInstanceV1,
  RigSlotV1,
  StereoSettingsV1,
} from "../../../app/types";
import { errorMessage } from "../../../lib/errors";
import { besideFile } from "../../../lib/paths";
import { fileName } from "../../../lib/tabShared";
import { openFilesOrType, saveFileOrType } from "../../../tauriDialogs";
import { RigDraftEditor } from "./rig-stereo/RigDraftEditor";
import { StereoWorkflowSection } from "./rig-stereo/StereoWorkflowSection";
import type { RequestFieldOptions, TrFn } from "./rig-stereo/types";
import { defaultStereoDraft, describeStereoConfigWarning } from "./rig-stereo/utils";

const IDENTITY_ROTATION: number[][] = [
  [1, 0, 0],
  [0, 1, 0],
  [0, 0, 1],
];

function createRigDraft(
  imageIds: number[],
  slotLabel: (imageId: number, index: number) => string,
): ProjectRigV1 {
  const slots: RigSlotV1[] = imageIds.map((imageId, index) => ({
    id: `s${index}`,
    label: slotLabel(imageId, index),
    rotation_rig_from_cam: IDENTITY_ROTATION.map((row) => row.slice()),
    translation_rig: null,
    lock_rotation: true,
    lock_translation: true,
  }));

  const instance: RigInstanceV1 = { id: "capture0", slots: {} };
  for (let index = 0; index < slots.length; index += 1) {
    instance.slots[slots[index].id] = imageIds[index];
  }

  return {
    version: 1,
    name: "rig",
    slots,
    instances: [instance],
  };
}

type RigStereoPanelProps = {
  state: ProjectStateResponse;
  selectedImageIds: Set<number>;
  rigDraft: ProjectRigV1 | null;
  setRigDraft: React.Dispatch<React.SetStateAction<ProjectRigV1 | null>>;
  rigInstanceIndex: number;
  setRigInstanceIndex: React.Dispatch<React.SetStateAction<number>>;
  stereoDraft: StereoSettingsV1 | null;
  setStereoDraft: React.Dispatch<React.SetStateAction<StereoSettingsV1 | null>>;
  requestSingleField: (opts: RequestFieldOptions) => Promise<string | null>;
  onError: (message: string | null) => void;
  onUpdateState: (state: ProjectStateResponse) => void;
  tr: TrFn;
};

export function RigStereoPanel({
  state,
  selectedImageIds,
  rigDraft,
  setRigDraft,
  rigInstanceIndex,
  setRigInstanceIndex,
  stereoDraft,
  setStereoDraft,
  requestSingleField,
  onError,
  onUpdateState,
  tr,
}: RigStereoPanelProps) {
  const images = state.project.images;
  const currentRig = rigDraft ?? state.project.rig ?? null;
  const stereoValue = stereoDraft ?? { ...defaultStereoDraft(currentRig), enabled: false };
  const stereoWarning = describeStereoConfigWarning(
    stereoValue,
    currentRig,
    state.project.editor.output_width,
  );

  function handleEnableRigMode(enabled: boolean) {
    if (!enabled) {
      setRigDraft(null);
      return;
    }

    const selected = Array.from(selectedImageIds).sort((a, b) => a - b);
    const chosen = selected.length > 0 ? selected : images.slice(0, 1).map((image) => image.id);
    if (chosen.length === 0) {
      onError("No images available for rig");
      return;
    }

    setRigDraft(createRigDraft(chosen, (_imageId, index) => `slot${index}`));
  }

  function handleCreateFromSelection() {
    const chosen = Array.from(selectedImageIds).sort((a, b) => a - b);
    if (chosen.length === 0) return;

    setRigDraft(
      createRigDraft(chosen, (imageId, index) => {
        const image = images.find((item) => item.id === imageId);
        return fileName(image?.image.path ?? `slot${index}`);
      }),
    );
    setRigInstanceIndex(0);
  }

  async function applyRig() {
    if (!rigDraft) return;
    onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_rig", { rig: rigDraft });
      onUpdateState(nextState);
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  async function clearRig() {
    if (!rigDraft) return;
    onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_rig", { rig: null });
      onUpdateState(nextState);
      setRigDraft(null);
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  async function exportRig() {
    if (!rigDraft) return;

    const suggested = state.project_path ? besideFile(state.project_path, "rig.json") : "rig.json";
    const outPath = await saveFileOrType(
      {
        title: tr("Export rig"),
        defaultPath: suggested,
        filters: [{ name: "JSON", extensions: ["json"] }],
      },
      () =>
        requestSingleField({
          title: tr("Export rig"),
          label: tr("Output path"),
          initialValue: suggested,
          placeholder: "/abs/path/to/rig.json",
          validate: (value) => (!value.trim() ? tr("Path is required") : null),
          confirmText: tr("Export"),
        }),
    );

    if (!outPath || !outPath.trim()) return;

    onError(null);
    try {
      await appInvoke<void>("project_export_rig", { out_path: outPath.trim() });
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  async function importRig() {
    const suggested = state.project_path ? besideFile(state.project_path, "rig.json") : "rig.json";
    const inPath = await openFilesOrType(
      {
        title: tr("Import rig"),
        multiple: false,
        filters: [{ name: "JSON", extensions: ["json"] }],
      },
      () =>
        requestSingleField({
          title: tr("Import rig"),
          label: tr("Rig JSON path"),
          initialValue: suggested,
          placeholder: "/abs/path/to/rig.json",
          validate: (value) => (!value.trim() ? tr("Path is required") : null),
          confirmText: tr("Import"),
        }),
    );

    if (!inPath || !inPath.trim()) return;

    onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_import_rig", {
        path: inPath.trim(),
      });
      onUpdateState(nextState);
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  async function applyStereo() {
    onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_stereo", {
        stereo: stereoValue,
      });
      onUpdateState(nextState);
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  async function clearStereo() {
    onError(null);
    try {
      const nextState = await appInvoke<ProjectStateResponse>("project_set_stereo", {
        stereo: null,
      });
      onUpdateState(nextState);
      setStereoDraft(null);
    } catch (error: unknown) {
      onError(errorMessage(error));
    }
  }

  return (
    <div className="rounded-box border-base-300 bg-base-100/80 mb-3 border p-3">
      <div className="mb-1.5 text-sm font-bold">Multi-camera Rig</div>
      <div className="text-base-content/60 mb-2.5 text-xs">
        Define fixed slot transforms and per-instance slot assignments.
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
          <input
            type="checkbox"
            checked={!!rigDraft}
            onChange={(e) => handleEnableRigMode(e.target.checked)}
          />
          Enable rig mode
        </label>

        <button disabled={selectedImageIds.size === 0} onClick={handleCreateFromSelection}>
          Create from selection
        </button>

        <button disabled={!rigDraft} onClick={() => void applyRig()}>
          Apply rig
        </button>

        <button disabled={!rigDraft} onClick={() => void clearRig()}>
          Clear rig
        </button>

        <button disabled={!rigDraft} onClick={() => void exportRig()}>
          Export rig…
        </button>

        <button onClick={() => void importRig()}>Import rig…</button>
      </div>

      {rigDraft ? (
        <RigDraftEditor
          rigDraft={rigDraft}
          images={images}
          rigInstanceIndex={rigInstanceIndex}
          setRigDraft={setRigDraft}
          setRigInstanceIndex={setRigInstanceIndex}
        />
      ) : null}

      <StereoWorkflowSection
        currentRig={currentRig}
        stereoValue={stereoValue}
        stereoWarning={stereoWarning}
        setStereoDraft={setStereoDraft}
        onApply={() => {
          void applyStereo();
        }}
        onClear={() => {
          void clearStereo();
        }}
      />
    </div>
  );
}
