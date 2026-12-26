import React from "react";
import { useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { useTr } from "../../i18n";
import { appInvoke } from "../../runtime";
import { planMultiRowCapture, type ShootingPlanInput } from "../assistant/shootingPlan";
import { PtButton } from "../widgets/PtButton";
import { PtNumberField } from "../widgets/PtNumberField";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Grid/layout shooting assistant (`gridsetup`/`aligntogrid`/
 * `fillyaw` implemented from the catalog's descriptions).
 *
 * - "Plan a multi-row capture": pure math — rows × columns, yaw/pitch
 *   steps and a capture checklist from lens FOV, target coverage and overlap.
 * - "Current grid": the detected grid over the solved poses with
 *   missing positions (the capture QA view) and a tolerance-gated
 *   snap-to-grid write (ADR-0006 pose-edit semantics).
 */

type GridRowReport = {
  pitch_deg: number;
  yaw_offset_deg: number;
  yaw_step_deg: number;
  columns: number;
  filled: number[];
  missing_yaw_deg: number[];
};

type GridInspection = {
  has_solution: boolean;
  rows: GridRowReport[];
};

const FRAME = { x: 160, y: 90, width: 640, height: 480 };

/** Visual map of one detected row: filled dots for captured shots, dashed
 * circles for missing positions (the fillyaw hints). */
function GridRowMap(props: { row: GridRowReport; index: number }) {
  const { row } = props;
  const centers: Array<{ yaw: number; missing: boolean }> = [];
  for (let k = 0; k < row.columns; k++) {
    const yaw = row.yaw_offset_deg + k * row.yaw_step_deg;
    centers.push({
      yaw,
      missing: row.missing_yaw_deg.some((m) => Math.abs(m - yaw) < row.yaw_step_deg / 2),
    });
  }
  const cell = 26;
  const width = Math.min(600, Math.max(row.columns, 1) * cell + 20);
  return (
    <div className="pt-grid-row-map" data-testid={`grid-row-${props.index}`}>
      <svg width={width} height={cell + 22} role="img">
        {centers.map((c, i) => {
          const cx = 10 + i * cell + cell / 2;
          return c.missing ? (
            <circle
              key={i}
              cx={cx}
              cy={cell / 2 + 4}
              r={9}
              fill="none"
              stroke="var(--pt-active-mark)"
              strokeDasharray="3 3"
              data-testid="grid-missing-cell"
            />
          ) : (
            <circle
              key={i}
              cx={cx}
              cy={cell / 2 + 4}
              r={7}
              fill="var(--pt-active-mark)"
              opacity={0.75}
            />
          );
        })}
      </svg>
      <div className="pt-grid-row-caption">
        {`row @ ${row.pitch_deg.toFixed(1)}° pitch — ${row.columns - row.missing_yaw_deg.length}/${row.columns} shots`}
      </div>
    </div>
  );
}

export function GridAssistantDialog(props: { onClose: () => void }) {
  const tr = useTr();
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const [inspection, setInspection] = React.useState<GridInspection | null>(null);
  const [tolerance, setTolerance] = React.useState(3);
  const [snapping, setSnapping] = React.useState(false);
  const [plan, setPlan] = React.useState<ShootingPlanInput>({
    hfovDeg: 60,
    vfovDeg: 40,
    coverageHDeg: 90,
    coverageVDeg: 50,
    overlapPct: 25,
    stagger: false,
  });

  const refresh = React.useCallback(async () => {
    setError(null);
    try {
      const report = await appInvoke<GridInspection>("grid_inspect", {});
      setInspection(report);
    } catch (error) {
      setError(String(error));
    }
  }, [setError]);

  React.useEffect(() => {
    void refresh();
  }, [refresh]);

  const snap = async () => {
    setError(null);
    setSnapping(true);
    try {
      const result = await appInvoke<{ state: ProjectStateResponse; snapped: number }>(
        "project_snap_poses_to_grid",
        { tolerance_deg: tolerance },
      );
      applyProjectState(result.state);
      await refresh();
    } catch (error) {
      setError(String(error));
    } finally {
      setSnapping(false);
    }
  };

  const computed = planMultiRowCapture(plan);
  const frame: PtWindowProps["frame"] = { ...FRAME, z: 70, open: true };
  const missingTotal = inspection?.rows.reduce((sum, r) => sum + r.missing_yaw_deg.length, 0) ?? 0;

  return (
    <PtWindow
      id="grid_assistant"
      title={tr("Grid assistant")}
      frame={frame}
      topZ={70}
      onFocus={() => {}}
      onClose={props.onClose}
      onMove={() => {}}
      onResize={() => {}}
    >
      <div className="pt-expset" data-testid="grid-assistant-dialog">
        <div className="pt-expset-section">{tr("Plan a multi-row capture")}</div>
        <div className="pt-grid-plan-inputs">
          <label>
            {tr("Shot H-FOV °")}
            <PtNumberField
              value={plan.hfovDeg}
              min={1}
              max={360}
              step={1}
              onCommit={(value) => setPlan((c) => ({ ...c, hfovDeg: value }))}
            />
          </label>
          <label>
            {tr("Shot V-FOV °")}
            <PtNumberField
              value={plan.vfovDeg}
              min={1}
              max={180}
              step={1}
              onCommit={(value) => setPlan((c) => ({ ...c, vfovDeg: value }))}
            />
          </label>
          <label>
            {tr("Coverage H °")}
            <PtNumberField
              value={plan.coverageHDeg}
              min={1}
              max={360}
              step={1}
              onCommit={(value) => setPlan((c) => ({ ...c, coverageHDeg: value }))}
            />
          </label>
          <label>
            {tr("Coverage V °")}
            <PtNumberField
              value={plan.coverageVDeg}
              min={1}
              max={180}
              step={1}
              onCommit={(value) => setPlan((c) => ({ ...c, coverageVDeg: value }))}
            />
          </label>
          <label>
            {tr("Overlap %")}
            <PtNumberField
              value={plan.overlapPct}
              min={0}
              max={90}
              step={5}
              onCommit={(value) => setPlan((c) => ({ ...c, overlapPct: value }))}
            />
          </label>
          <label className="pt-checkbox-row">
            <input
              type="checkbox"
              checked={plan.stagger}
              onChange={(event) => setPlan((c) => ({ ...c, stagger: event.target.checked }))}
            />
            <span>{tr("Stagger odd rows")}</span>
          </label>
        </div>
        <div className="pt-grid-plan-result" data-testid="grid-plan-result">
          {tr("{rows} rows × {cols} columns — {shots} shots total", {
            rows: computed.rows.length,
            cols: computed.rows[0]?.columns ?? 0,
            shots: computed.shotCount,
          })}
          <div className="pt-grid-plan-checklist">
            {computed.rows.map((row, i) => (
              <div key={i}>
                {tr("Row {n}: pitch {pitch}°, start yaw {yaw}°, {cols} shots stepping {step}°", {
                  n: i + 1,
                  pitch: row.pitchDeg.toFixed(1),
                  yaw: row.yawStartDeg.toFixed(1),
                  cols: row.columns,
                  step: row.yawStepDeg.toFixed(1),
                })}
              </div>
            ))}
          </div>
        </div>

        <div className="pt-expset-section">{tr("Current capture grid (after Align)")}</div>
        {inspection === null ? (
          <div>{tr("Loading…")}</div>
        ) : !inspection.has_solution ? (
          <div>{tr("No camera solution yet — run Align to detect the capture grid.")}</div>
        ) : (
          <>
            {inspection.rows.map((row, i) => (
              <GridRowMap key={i} row={row} index={i} />
            ))}
            <div>
              {missingTotal > 0
                ? tr("{count} grid position(s) missing — dashed circles above.", {
                    count: missingTotal,
                  })
                : tr("All detected grid positions are captured.")}
            </div>
            <div className="pt-expset-row">
              <span className="pt-expset-label">{tr("Snap tolerance °")}</span>
              <PtNumberField
                value={tolerance}
                min={0.5}
                max={45}
                step={0.5}
                onCommit={(value) => setTolerance(value)}
                title={tr(
                  "Poses within this tolerance of a grid position (both axes) move onto it; anything further stays put.",
                )}
              />
              <PtButton disabled={snapping} onClick={() => void snap()}>
                {tr("Snap to grid")}
              </PtButton>
            </div>
          </>
        )}
      </div>
    </PtWindow>
  );
}
