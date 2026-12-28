import type { RecoveryPointResponse } from "../../app/types";
import type { I18nVars } from "../../i18n";
import { useTr } from "../../i18n";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Recovery point window: the removed recovery banner rehosted under
 * File ▸ Restore Recovery Point… — restore the autosave or a listed snapshot.
 */
export function RecoveryWindow(props: {
  recoveryPoints: RecoveryPointResponse[];
  fileName: (path: string) => string;
  frame: PtWindowProps["frame"];
  topZ: number;
  onFocus: () => void;
  onClose: () => void;
  onMove: (x: number, y: number) => void;
  onResize: (width: number, height: number) => void;
  /** The dialog was raised because the untitled session's
   * autosave exists; "Restore autosave" restores that one (the boot restore
   * had opened the last saved project over it). */
  restoreUntitled?: boolean;
  onRestoreAutosave: () => void;
  onRestorePoint: (snapshotPath: string) => void;
  tr: (key: string, vars?: I18nVars) => string;
}) {
  const tr = useTr();
  return (
    <PtWindow
      id="recovery"
      title={tr("Restore Recovery Point...")}
      frame={props.frame}
      topZ={props.topZ}
      onFocus={props.onFocus}
      onClose={props.onClose}
      onMove={props.onMove}
      onResize={props.onResize}
    >
      <div className="flex flex-col gap-3 p-3 text-sm">
        {props.restoreUntitled ? (
          <div className="pt-recovery-note" data-testid="recovery-untitled-note">
            {props.tr(
              "An autosave from a previous unsaved session was found. Restore it? The currently open project stays untouched on disk.",
            )}
          </div>
        ) : null}
        <div className="flex flex-wrap gap-2">
          <PtButton variant="primary" onClick={props.onRestoreAutosave}>
            {props.tr("Restore autosave")}
          </PtButton>
          <PtButton onClick={props.onClose}>{props.tr("Dismiss")}</PtButton>
        </div>

        {props.recoveryPoints.length > 0 ? (
          <div className="flex flex-col gap-2">
            <div className="pt-field-label">{props.tr("Recent recovery points")}</div>
            {props.recoveryPoints.slice(0, 6).map((point) => (
              <div
                key={point.snapshot_path}
                className="flex flex-wrap items-center gap-2 rounded border border-[var(--pt-separator)] p-2"
              >
                <div className="min-w-0 flex-1">
                  <div className="truncate">
                    [{point.kind}] {point.created_at ?? props.fileName(point.snapshot_path)}
                  </div>
                  <div className="truncate text-xs opacity-60">
                    {point.diff_vs_current.length > 0
                      ? `Diff: ${point.diff_vs_current.join(", ")}`
                      : "Diff: (none)"}
                  </div>
                </div>
                <PtButton onClick={() => props.onRestorePoint(point.snapshot_path)}>
                  {props.tr("Restore to disk")}
                </PtButton>
              </div>
            ))}
          </div>
        ) : null}
      </div>
    </PtWindow>
  );
}
