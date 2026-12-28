import React from "react";
import { useAppStore } from "../../app/store";
import type { PlanarSuggestion } from "../../app/types";
import type { CommandActions } from "../../commands/types";
import { helpIdForTab } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import { useTr } from "../../i18n";
import type { WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import type { UiMode, UiModeTabId } from "../../uiMode";
import { CpTableRow } from "./CpTableRow";
import { MainToolbar } from "./MainToolbar";
import { PtMenuBar } from "./MenuBar";
import type { PtMenuItem } from "./menuTree";
import { PanelHost } from "./PanelHost";
import type { PtPanelState } from "./panels";
import { PlanarSuggestionBanner } from "./PlanarSuggestionBanner";
import { SidebarNav } from "./SidebarNav";
import { WindowLayer, type WindowLayerState } from "./WindowLayer";

export type MainShellProps = {
  sourceImagesView: "list" | "thumbnails";
  tr: (key: string, vars?: I18nVars) => string;
  /** In-window menu bar is rendered only where no native menu bar exists. */
  showInWindowMenuBar: boolean;
  menuBridge: {
    run: (commandId: string) => void;
    isEntryDisabled: (entry: PtMenuItem) => boolean;
    formatAccel: (accel: string) => string;
  };
  enabledById: Record<string, boolean>;
  commandActions: CommandActions;
  error: string | null;
  /** PlanarMosaic suggestion banner state (null = hidden). */
  planarSuggestion: PlanarSuggestion | null;
  planarSuggestionMessage: string;
  onDismissPlanarSuggestion: () => void;
  onSwitchToPlanarMosaic: () => void;
  tab: UiModeTabId;
  panels: PtPanelState[];
  uiMode: UiMode;
  layout: WorkspaceLayoutV2;
  windows: WindowLayerState;
  helpLabel: (topic: string) => string;
  onSetUiMode: (mode: UiMode) => void;
  onSelectPanel: (id: UiModeTabId) => void;
};

export function MainShell(props: MainShellProps) {
  const tr = useTr();
  const setLayout = useAppStore((store) => store.setLayout);
  const mainRef = React.useRef<HTMLDivElement | null>(null);
  // Switching panels replaces the content; keep leftover scroll from the
  // previous panel from carrying over.
  React.useEffect(() => {
    if (mainRef.current) {
      mainRef.current.scrollTop = 0;
    }
  }, [props.tab]);

  return (
    <div className="pt-root">
      {props.showInWindowMenuBar ? (
        <PtMenuBar
          run={props.menuBridge.run}
          isEntryDisabled={props.menuBridge.isEntryDisabled}
          formatAccel={props.menuBridge.formatAccel}
        />
      ) : null}

      <MainToolbar
        tr={props.tr}
        enabled={props.enabledById}
        sourceImagesView={props.sourceImagesView}
        panoramaEditorOpen={props.layout.windows.panorama_editor.open}
        onRun={props.menuBridge.run}
      />

      <div className="pt-shell-body">
        {props.layout.sidebar.visible ? (
          <SidebarNav
            panels={props.panels}
            activeTab={props.tab}
            uiMode={props.uiMode}
            onSelect={props.onSelectPanel}
            onSetUiMode={props.onSetUiMode}
            onCollapse={() =>
              setLayout((prev) => ({ ...prev, sidebar: { ...prev.sidebar, visible: false } }))
            }
          />
        ) : (
          <button
            type="button"
            className="pt-collapse-btn self-start"
            aria-label={tr("Show sidebar")}
            title={tr("Show sidebar")}
            onClick={() =>
              setLayout((prev) => ({ ...prev, sidebar: { ...prev.sidebar, visible: true } }))
            }
          >
            »
          </button>
        )}

        <div className="pt-main">
          {props.planarSuggestion ? (
            <PlanarSuggestionBanner
              suggestion={props.planarSuggestion}
              message={props.planarSuggestionMessage}
              onDismiss={props.onDismissPlanarSuggestion}
              onSwitchToPlanarMosaic={props.onSwitchToPlanarMosaic}
            />
          ) : null}
          {props.error ? <pre className="pt-prose-error">{props.error}</pre> : null}

          <div ref={mainRef} className="flex min-h-0 flex-1 flex-col overflow-hidden">
            <PanelHost
              tab={props.tab}
              commandActions={props.commandActions}
              helpLabel={props.helpLabel}
              onOpenHelp={props.commandActions.help_open}
            />

            {props.layout.cp_table.open ? (
              <CpTableRow
                height={props.layout.cp_table.height_px}
                onOpenHelp={() => props.commandActions.help_open(helpIdForTab("control_points"))}
              />
            ) : null}
          </div>

          <WindowLayer
            {...props.windows}
            layout={props.layout}
            commandActions={props.commandActions}
            tr={props.tr}
          />
        </div>
      </div>
    </div>
  );
}
