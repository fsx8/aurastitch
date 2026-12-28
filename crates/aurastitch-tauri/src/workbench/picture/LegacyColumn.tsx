import type { CommandActions } from "../../commands/types";
import { useTr } from "../../i18n";
import type { UiModeTabId } from "../../uiMode";
import { PanelHost } from "../shell/PanelHost";
import { PT_PANELS } from "../shell/panels";
import { Segmented } from "./controls/Segmented";

const EXTRA_LABELS: Partial<Record<UiModeTabId, string>> = {
  batch_stitcher: "Batch Stitcher",
  batch_builder: "Batch Builder",
};

/** An old panel in the place of the column, until its new form is there. */
export function LegacyColumn(props: {
  panels: UiModeTabId[];
  open: UiModeTabId;
  commandActions: CommandActions;
  helpLabel: (topic: string) => string;
  onOpen: (tab: UiModeTabId) => void;
}) {
  const tr = useTr();
  const label = (tab: UiModeTabId) =>
    tr(EXTRA_LABELS[tab] ?? PT_PANELS.find((panel) => panel.id === tab)?.label ?? tab);
  return (
    <div className="pw-legacy">
      {props.panels.length > 1 ? (
        <Segmented
          label={tr("Settings")}
          className="pw-wide"
          choices={props.panels.map((tab) => ({ value: tab, label: label(tab) }))}
          value={props.open}
          onChange={props.onOpen}
        />
      ) : null}
      <div className="pw-legacy-panel">
        <PanelHost
          tab={props.open}
          commandActions={props.commandActions}
          helpLabel={props.helpLabel}
          onOpenHelp={props.commandActions.help_open}
        />
      </div>
    </div>
  );
}
