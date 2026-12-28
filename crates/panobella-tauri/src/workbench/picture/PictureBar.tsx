import { useTr } from "../../i18n";
import { formatKeyCombo } from "../../shortcuts/keys";
import { Segmented } from "./controls/Segmented";
import { RedoIcon, UndoIcon } from "./icons";
import type { PictureMode } from "./pictureState";
import { MODES } from "./registry";

/** The bar at the top: what is open, what to work on, and the way out. */
export function PictureBar(props: {
  title: string;
  photos: number;
  mode: PictureMode;
  busy: boolean;
  canUndo: boolean;
  canRedo: boolean;
  exporting: boolean;
  canExport: boolean;
  onMode: (mode: PictureMode) => void;
  onUndo: () => void;
  onRedo: () => void;
  onExport: () => void;
  onCancel: () => void;
}) {
  const tr = useTr();
  const undo = tr("Undo");
  const redo = tr("Redo");
  return (
    <header className="pw-bar">
      <strong title={props.title}>{props.title}</strong>
      <span className="pw-count">
        {props.photos === 1 ? tr("1 photo") : tr("{count} photos", { count: props.photos })}
      </span>
      {props.busy ? null : (
        <Segmented
          label={tr("What to work on")}
          className="pw-modes"
          choices={MODES.map((entry, index) => ({
            value: entry.id,
            label: tr(entry.title),
            title: `${tr(entry.title)} (${index + 1})`,
            icon: <entry.icon size={15} />,
          }))}
          value={props.mode}
          onChange={props.onMode}
        />
      )}
      <span className="pw-grow" />
      <button
        type="button"
        className="pw-icon"
        aria-label={undo}
        title={`${undo} (${formatKeyCombo("Mod+Z")})`}
        disabled={!props.canUndo}
        onClick={props.onUndo}
      >
        <UndoIcon />
      </button>
      {props.busy ? (
        <button type="button" className="pw-btn" onClick={props.onCancel}>
          {tr("Cancel")}
        </button>
      ) : (
        <>
          <button
            type="button"
            className="pw-icon"
            aria-label={redo}
            title={`${redo} (${formatKeyCombo("Mod+Shift+Z")})`}
            disabled={!props.canRedo}
            onClick={props.onRedo}
          >
            <RedoIcon />
          </button>
          <button
            type="button"
            className="pw-btn pw-primary pw-export"
            title={`${tr("Export")} (${formatKeyCombo("Mod+E")})`}
            aria-pressed={props.exporting}
            disabled={!props.canExport}
            onClick={props.onExport}
          >
            {tr("Export")}
          </button>
        </>
      )}
    </header>
  );
}
