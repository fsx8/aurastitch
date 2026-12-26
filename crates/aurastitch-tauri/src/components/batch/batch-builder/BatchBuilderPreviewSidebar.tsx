import React from "react";
import type { BuilderPlan, TrFn } from "./types";
import { sortedKeys } from "./utils";

export const BatchBuilderPreviewSidebar = React.memo(function BatchBuilderPreviewSidebar(props: {
  tr: TrFn;
  plan: BuilderPlan;
  selectedGroupId: string | null;
  onSelectGroup: (groupId: string) => void;
}) {
  const { tr, plan, selectedGroupId, onSelectGroup } = props;

  return (
    <div className="as-panel">
      <div className="as-panel-body">
        <div className="text-sm font-semibold">{tr("Preview")}</div>
        <div className="text-base-content/60 mt-1 text-sm">
          {tr("{count} groups, {unassigned} unassigned.", {
            count: plan.manifest.groups.length,
            unassigned: plan.manifest.unassigned.length,
          })}
        </div>
        <div className="text-base-content/50 mt-1 text-xs">
          {tr("Review warnings and explanations before exporting or creating projects.")}
        </div>

        {plan.manifest.warnings.length ? (
          <div className="as-status-note as-status-warning mt-3">
            <div className="text-sm font-semibold">{tr("Warnings")}</div>
            <div className="mt-2 grid gap-1 text-sm">
              {plan.manifest.warnings.slice(0, 10).map((warning, index) => (
                <div key={index}>- {warning}</div>
              ))}
            </div>
          </div>
        ) : null}

        <div className="mt-3 flex max-h-[32rem] flex-col gap-2 overflow-auto">
          {plan.manifest.groups.map((group) => {
            const selected = group.id === selectedGroupId;
            const slotKeys = sortedKeys(group.slots);
            const images = slotKeys.reduce(
              (count, slot) => count + (group.slots[slot]?.length ?? 0),
              0,
            );
            const bracketCount = group.brackets?.length ?? 0;
            return (
              <button
                key={group.id}
                className={
                  selected
                    ? "rounded-box border-primary/30 bg-primary/10 border p-3 text-left"
                    : "rounded-box border-base-300 bg-base-100 border p-3 text-left"
                }
                onClick={() => onSelectGroup(group.id)}
              >
                <div className="text-sm font-semibold">
                  {group.name?.trim()
                    ? group.name
                    : group.capture_time?.trim()
                      ? group.capture_time
                      : group.id.slice(0, 10)}
                </div>
                <div className="text-base-content/60 mt-1 text-xs">
                  {images} {tr("images")} · {slotKeys.length} {tr("slots")} · {bracketCount}{" "}
                  {tr("brackets")}
                </div>
              </button>
            );
          })}
          {plan.manifest.groups.length === 0 ? (
            <div className="text-base-content/50 text-sm">{tr("(no groups)")}</div>
          ) : null}
        </div>
      </div>
    </div>
  );
});
