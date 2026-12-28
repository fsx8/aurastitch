import React from "react";
import { useAppStore } from "../../app/store";
import { useTr } from "../../i18n";
import { clampCpTableHeightPx } from "../../layout/workspaceLayout";
import { ControlPointsTableDock } from "../docks/ControlPointsTableDock";

/** The control point table under the work area, with its resize edge. */
export function CpTableRow(props: { height: number; onOpenHelp: () => void }) {
  const tr = useTr();
  const setLayout = useAppStore((store) => store.setLayout);

  const startCpTableResize = (event: React.MouseEvent) => {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = props.height;
    const onMove = (moveEvent: MouseEvent) => {
      const delta = startY - moveEvent.clientY;
      setLayout((prev) => ({
        ...prev,
        cp_table: { ...prev.cp_table, height_px: clampCpTableHeightPx(startHeight + delta) },
      }));
    };
    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  };

  return (
    <div
      className="flex flex-none flex-col border-t border-[var(--pt-separator)]"
      // Dock height is a persisted user-resizable pixel value; inline
      // style is the only way to express it (allowlisted like the
      // PtWindow geometry in refactorGuardrails.test.ts).
      style={{ height: clampCpTableHeightPx(props.height) }}
      data-testid="cp-table-dock"
      role="region"
      aria-label={tr("Control Points Table")}
    >
      <div
        className="h-1 cursor-row-resize bg-transparent"
        role="separator"
        aria-label={tr("Resize Control Points Table")}
        onMouseDown={startCpTableResize}
      />
      {/** The real content (filters + CP rows), fed by
       * `cp_list`; live with CP edits via the project state. */}
      <ControlPointsTableDock onOpenHelp={props.onOpenHelp} />
    </div>
  );
}
