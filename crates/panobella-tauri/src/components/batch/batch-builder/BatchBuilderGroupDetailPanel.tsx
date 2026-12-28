import React from "react";
import type { GroupingManifestGroupV1, GroupingManifestV1, TrFn } from "./types";
import { memberPathsForGroup, reconcileGroupAfterMembershipEdit, sortedKeys } from "./utils";

export const BatchBuilderGroupDetailPanel = React.memo(
  function BatchBuilderGroupDetailPanel(props: {
    tr: TrFn;
    selectedGroup: GroupingManifestGroupV1 | null;
    onUpdateManifest: (mutator: (manifest: GroupingManifestV1) => void) => void;
  }) {
    const { tr, selectedGroup, onUpdateManifest } = props;

    return (
      <div className="as-panel">
        <div className="as-panel-body">
          <div className="text-sm font-semibold">{tr("Group detail")}</div>
          <div className="text-base-content/60 mt-1 text-sm">
            {tr(
              "Inspect slot membership and rename groups without changing the underlying image order.",
            )}
          </div>
          {!selectedGroup ? (
            <div className="text-base-content/60 mt-3 text-sm">
              {tr("Select a group to inspect and apply overrides.")}
            </div>
          ) : (
            <>
              <label className="as-field mt-3">
                {tr("Name (override)")}
                <input
                  aria-label="group-name-override"
                  className="input input-bordered input-sm w-full"
                  value={selectedGroup.name ?? ""}
                  onChange={(e) => {
                    const value = e.target.value;
                    onUpdateManifest((manifest) => {
                      const group = manifest.groups.find((entry) => entry.id === selectedGroup.id);
                      if (group) group.name = value.trim() ? value : null;
                    });
                  }}
                  placeholder={tr("(optional)")}
                />
              </label>

              <div className="text-base-content/60 mt-3 text-sm">{tr("Slots")}</div>
              <div className="mt-2 grid max-h-[24rem] gap-2 overflow-auto">
                {sortedKeys(selectedGroup.slots).map((slot) => {
                  const images = selectedGroup.slots[slot] ?? [];
                  return (
                    <div
                      key={slot}
                      className="rounded-box border-base-300 bg-base-200/40 border p-3"
                    >
                      <div className="text-sm font-semibold">{slot}</div>
                      <div className="mt-2 grid gap-2">
                        {images.map((image) => (
                          <div key={image} className="flex items-center justify-between gap-2">
                            <div className="text-base-content/80 truncate text-xs">{image}</div>
                            <button
                              className="btn btn-xs btn-ghost"
                              onClick={() => {
                                onUpdateManifest((manifest) => {
                                  const groupIndex = manifest.groups.findIndex(
                                    (entry) => entry.id === selectedGroup.id,
                                  );
                                  const group =
                                    groupIndex >= 0 ? manifest.groups[groupIndex] : null;
                                  if (!group) return;
                                  group.slots[slot] = (group.slots[slot] ?? []).filter(
                                    (path) => path !== image,
                                  );
                                  reconcileGroupAfterMembershipEdit(group);
                                  if (memberPathsForGroup(group).length === 0) {
                                    manifest.groups.splice(groupIndex, 1);
                                  }
                                  manifest.unassigned = manifest.unassigned ?? [];
                                  if (!manifest.unassigned.some((entry) => entry.path === image)) {
                                    manifest.unassigned.push({
                                      path: image,
                                      reason: "manual_unassigned",
                                    });
                                  }
                                });
                              }}
                              aria-label="unassign-image"
                            >
                              {tr("Unassign")}
                            </button>
                          </div>
                        ))}
                        {images.length === 0 ? (
                          <div className="text-base-content/50 text-sm">{tr("(empty)")}</div>
                        ) : null}
                      </div>
                    </div>
                  );
                })}
              </div>
            </>
          )}
        </div>
      </div>
    );
  },
);
