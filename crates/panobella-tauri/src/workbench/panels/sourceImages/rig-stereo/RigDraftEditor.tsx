import React from "react";
import type { ProjectImageV1, ProjectRigV1 } from "../../../../app/types";
import { fileName } from "../../../../lib/tabShared";
import { cn } from "../../../../lib/ui";

type RigDraftEditorProps = {
  rigDraft: ProjectRigV1;
  images: ProjectImageV1[];
  rigInstanceIndex: number;
  setRigDraft: React.Dispatch<React.SetStateAction<ProjectRigV1 | null>>;
  setRigInstanceIndex: React.Dispatch<React.SetStateAction<number>>;
};

export function RigDraftEditor({
  rigDraft,
  images,
  rigInstanceIndex,
  setRigDraft,
  setRigInstanceIndex,
}: RigDraftEditorProps) {
  return (
    <div className="mt-3 flex flex-col gap-2.5">
      <label className="text-base-content/70 text-xs">
        Rig name
        <input
          className="input input-bordered mt-1 w-full"
          value={rigDraft.name}
          onChange={(e) => setRigDraft({ ...rigDraft, name: e.target.value })}
        />
      </label>

      <div className="flex flex-wrap items-center gap-2">
        <label className="text-base-content/70 text-xs">
          Instance
          <select
            className="select select-bordered select-sm ml-2"
            value={String(rigInstanceIndex)}
            onChange={(e) => setRigInstanceIndex(Number(e.target.value))}
          >
            {rigDraft.instances.map((instance, index) => (
              <option key={instance.id + index} value={index}>
                {index}: {instance.id}
              </option>
            ))}
          </select>
        </label>

        <button
          className="btn btn-sm"
          onClick={() => {
            const next = { ...rigDraft };
            const id = `capture${next.instances.length}`;
            next.instances = [...next.instances, { id, slots: {} }];
            setRigDraft(next);
            setRigInstanceIndex(next.instances.length - 1);
          }}
        >
          Add instance
        </button>
        <button
          className="btn btn-sm"
          disabled={rigDraft.instances.length <= 1}
          onClick={() => {
            const next = { ...rigDraft };
            next.instances = next.instances.filter(
              (_instance, index) => index !== rigInstanceIndex,
            );
            setRigDraft(next);
            setRigInstanceIndex(0);
          }}
        >
          Remove instance
        </button>
      </div>

      <div className="text-base-content/70 text-xs font-bold">Slot assignments</div>
      <div className="grid items-center gap-2 md:grid-cols-[140px_minmax(0,1fr)]">
        {rigDraft.slots.map((slot) => {
          const instance = rigDraft.instances[rigInstanceIndex];
          const current = instance?.slots?.[slot.id];
          const missing = current === undefined;
          return (
            <React.Fragment key={slot.id}>
              <div
                className={cn("font-mono text-xs", missing ? "text-error" : "text-base-content/80")}
              >
                {slot.id}
              </div>
              <select
                className="select select-bordered select-sm w-full"
                value={current === undefined ? "" : String(current)}
                onChange={(e) => {
                  const value = e.target.value;
                  const next = { ...rigDraft };
                  const nextInstance = { ...next.instances[rigInstanceIndex] };
                  const slotsMap = { ...(nextInstance.slots ?? {}) };
                  if (value === "") delete slotsMap[slot.id];
                  else slotsMap[slot.id] = Number(value);
                  nextInstance.slots = slotsMap;
                  next.instances = next.instances.map((item, index) =>
                    index === rigInstanceIndex ? nextInstance : item,
                  );
                  setRigDraft(next);
                }}
              >
                <option value="">(unassigned)</option>
                {images.map((image) => (
                  <option key={image.id} value={image.id}>
                    {image.id}: {fileName(image.image.path)}
                  </option>
                ))}
              </select>
            </React.Fragment>
          );
        })}
      </div>

      <div className="text-base-content/70 mt-1.5 text-xs font-bold">Slots</div>
      <div className="flex flex-col gap-2.5">
        {rigDraft.slots.map((slot, slotIndex) => (
          <div key={slot.id} className="rounded-box border-base-300 bg-base-100 border p-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <div className="font-mono text-xs font-bold">{slot.id}</div>
              <input
                className="input input-bordered input-sm min-w-40 flex-1"
                value={slot.label}
                onChange={(e) => {
                  const next = { ...rigDraft };
                  next.slots = next.slots.map((item, index) =>
                    index === slotIndex ? { ...item, label: e.target.value } : item,
                  );
                  setRigDraft(next);
                }}
                placeholder="Label"
              />
              <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
                <input
                  type="checkbox"
                  checked={slot.lock_rotation}
                  onChange={(e) => {
                    const next = { ...rigDraft };
                    next.slots = next.slots.map((item, index) =>
                      index === slotIndex ? { ...item, lock_rotation: e.target.checked } : item,
                    );
                    setRigDraft(next);
                  }}
                />
                Lock rot
              </label>
              <label className="text-base-content/70 flex items-center gap-1.5 text-xs">
                <input
                  type="checkbox"
                  checked={slot.lock_translation}
                  onChange={(e) => {
                    const next = { ...rigDraft };
                    next.slots = next.slots.map((item, index) =>
                      index === slotIndex ? { ...item, lock_translation: e.target.checked } : item,
                    );
                    setRigDraft(next);
                  }}
                />
                Lock trans
              </label>
              <button
                className="btn btn-sm"
                onClick={() => {
                  const next = { ...rigDraft };
                  const removedId = slot.id;
                  next.slots = next.slots.filter((_item, index) => index !== slotIndex);
                  next.instances = next.instances.map((instance) => {
                    const slots = { ...(instance.slots ?? {}) };
                    delete slots[removedId];
                    return { ...instance, slots };
                  });
                  setRigDraft(next);
                }}
              >
                Remove
              </button>
            </div>

            <div className="mt-2 flex flex-wrap gap-2">
              <label className="text-base-content/60 text-[11px]">
                Translation (rig)
                <div className="mt-1 flex gap-1.5">
                  {([0, 1, 2] as const).map((axis) => (
                    <input
                      key={axis}
                      type="number"
                      step="0.01"
                      className="input input-bordered input-sm w-24"
                      value={(slot.translation_rig ?? [0, 0, 0])[axis]}
                      onChange={(e) => {
                        const value = Number(e.target.value);
                        const translation = [...(slot.translation_rig ?? [0, 0, 0])] as [
                          number,
                          number,
                          number,
                        ];
                        translation[axis] = value;
                        const next = { ...rigDraft };
                        next.slots = next.slots.map((item, index) =>
                          index === slotIndex ? { ...item, translation_rig: translation } : item,
                        );
                        setRigDraft(next);
                      }}
                    />
                  ))}
                  <button
                    className="btn btn-sm"
                    onClick={() => {
                      const next = { ...rigDraft };
                      next.slots = next.slots.map((item, index) =>
                        index === slotIndex ? { ...item, translation_rig: null } : item,
                      );
                      setRigDraft(next);
                    }}
                  >
                    Clear
                  </button>
                </div>
              </label>
            </div>

            <div className="text-base-content/60 mt-2 text-[11px]">Rotation (rig_from_cam)</div>
            <div className="mt-1 grid gap-1.5 sm:grid-cols-3">
              {(
                slot.rotation_rig_from_cam ?? [
                  [1, 0, 0],
                  [0, 1, 0],
                  [0, 0, 1],
                ]
              ).flatMap((row, rowIndex) =>
                row.map((value, columnIndex) => (
                  <input
                    key={`${rowIndex}-${columnIndex}`}
                    type="number"
                    step="0.0001"
                    className="input input-bordered input-sm w-24"
                    value={value}
                    onChange={(e) => {
                      const nextValue = Number(e.target.value);
                      const matrix = (
                        slot.rotation_rig_from_cam ?? [
                          [1, 0, 0],
                          [0, 1, 0],
                          [0, 0, 1],
                        ]
                      ).map((matrixRow) => matrixRow.slice());
                      matrix[rowIndex][columnIndex] = nextValue;
                      const next = { ...rigDraft };
                      next.slots = next.slots.map((item, index) =>
                        index === slotIndex ? { ...item, rotation_rig_from_cam: matrix } : item,
                      );
                      setRigDraft(next);
                    }}
                  />
                )),
              )}
            </div>
          </div>
        ))}

        <button
          className="btn btn-sm"
          onClick={() => {
            const next = { ...rigDraft };
            const id = `s${next.slots.length}`;
            next.slots = [
              ...next.slots,
              {
                id,
                label: id,
                rotation_rig_from_cam: [
                  [1, 0, 0],
                  [0, 1, 0],
                  [0, 0, 1],
                ],
                translation_rig: null,
                lock_rotation: true,
                lock_translation: true,
              },
            ];
            setRigDraft(next);
          }}
        >
          Add slot
        </button>
      </div>
    </div>
  );
}
