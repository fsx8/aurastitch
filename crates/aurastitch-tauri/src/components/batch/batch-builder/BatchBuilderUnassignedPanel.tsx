import React from "react";
import type { GroupingManifestGroupV1, GroupingManifestV1, TrFn } from "./types";
import { reconcileGroupAfterMembershipEdit, sortedKeys } from "./utils";

export const BatchBuilderUnassignedPanel = React.memo(function BatchBuilderUnassignedPanel(props: {
  tr: TrFn;
  manifest: GroupingManifestV1;
  selectedGroup: GroupingManifestGroupV1 | null;
  assignmentSlots: Record<string, string>;
  setAssignmentSlots: React.Dispatch<React.SetStateAction<Record<string, string>>>;
  onUpdateManifest: (mutator: (manifest: GroupingManifestV1) => void) => void;
}) {
  const { tr, manifest, selectedGroup, assignmentSlots, setAssignmentSlots, onUpdateManifest } =
    props;

  return (
    <div className="as-panel">
      <div className="as-panel-body">
        <div className="text-sm font-semibold">{tr("Unassigned")}</div>
        <div className="text-base-content/60 mt-1 text-sm">
          {tr(
            "Route outliers into a selected slot or leave them excluded from the final manifest.",
          )}
        </div>
        <div className="mt-3 grid max-h-[26rem] gap-2 overflow-auto">
          {manifest.unassigned.map((unassigned) => (
            <div
              key={unassigned.path}
              className="rounded-box border-base-300 bg-base-200/40 border p-3"
            >
              <div className="text-base-content/80 truncate text-xs">{unassigned.path}</div>
              <div className="text-base-content/60 mt-1 text-xs">{unassigned.reason}</div>
              {selectedGroup ? (
                <label className="text-base-content/80 mt-2 flex items-center gap-2 text-xs">
                  {tr("Assign slot")}
                  <select
                    className="select select-bordered select-xs"
                    value={
                      assignmentSlots[unassigned.path] ??
                      sortedKeys(selectedGroup.slots)[0] ??
                      "cam0"
                    }
                    onChange={(e) =>
                      setAssignmentSlots((prev) => ({
                        ...prev,
                        [unassigned.path]: e.target.value,
                      }))
                    }
                    aria-label={`assign-slot-${unassigned.path}`}
                  >
                    {(() => {
                      const slotKeys = sortedKeys(selectedGroup.slots);
                      const values = slotKeys.length > 0 ? slotKeys : ["cam0"];
                      return values.map((slot) => (
                        <option key={slot} value={slot}>
                          {slot}
                        </option>
                      ));
                    })()}
                  </select>
                </label>
              ) : null}
              <button
                className="btn btn-xs mt-2"
                disabled={!selectedGroup}
                onClick={() => {
                  if (!selectedGroup) return;
                  const slot =
                    assignmentSlots[unassigned.path] ??
                    sortedKeys(selectedGroup.slots)[0] ??
                    "cam0";
                  onUpdateManifest((manifestValue) => {
                    const group = manifestValue.groups.find(
                      (entry) => entry.id === selectedGroup.id,
                    );
                    if (!group) return;
                    group.slots[slot] = group.slots[slot] ?? [];
                    if (!group.slots[slot].includes(unassigned.path)) {
                      group.slots[slot].push(unassigned.path);
                    }
                    reconcileGroupAfterMembershipEdit(group);
                    manifestValue.unassigned = (manifestValue.unassigned ?? []).filter(
                      (entry) => entry.path !== unassigned.path,
                    );
                  });
                  setAssignmentSlots((prev) => {
                    const next = { ...prev };
                    delete next[unassigned.path];
                    return next;
                  });
                }}
                aria-label="assign-unassigned"
              >
                {tr("Assign to selected")}
              </button>
            </div>
          ))}
          {manifest.unassigned.length === 0 ? (
            <div className="text-base-content/50 text-sm">{tr("(none)")}</div>
          ) : null}
        </div>
      </div>
    </div>
  );
});
