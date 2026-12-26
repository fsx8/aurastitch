import React from "react";
import { cn } from "../../lib/ui";
import { useTr } from "../../i18n";
import type { UiMode, UiModeTabId } from "../../uiMode";
import type { PtPanelState } from "./panels";

/**
 * Static sidebar: 12 icon+label items in fixed order, the
 * collapse chevron («) at the bottom-left, and the Simple/Advanced radio.
 * The chevron toggles `layout.sidebar.visible` (the re-open « » button lives
 * in MainShell). The radio toggles `preferences.ui_mode`, which filters the
 * panel set (Simple mode) and routes on switch.
 */
export function SidebarNav(props: {
  panels: PtPanelState[];
  activeTab: string;
  uiMode: UiMode;
  onSelect: (id: UiModeTabId) => void;
  onSetUiMode: (mode: UiMode) => void;
  onCollapse: () => void;
}) {
  const tr = useTr();
  return (
    <nav className="pt-sidebar" aria-label="Panels">
      <div className="pt-sidebar-list">
        {props.panels.map((panel) => {
          const Glyph = panel.icon;
          const active = props.activeTab === panel.id;
          return (
            <button
              key={panel.id}
              type="button"
              className={cn("pt-sidebar-item", active && "pt-sidebar-item-active")}
              aria-label={tr("Open {panel} panel", { panel: panel.label })}
              aria-current={active ? "page" : undefined}
              disabled={!panel.enabled}
              title={!panel.enabled ? tr("Add images to enable this panel") : undefined}
              onClick={() => props.onSelect(panel.id)}
              data-panel-id={panel.id}
            >
              <Glyph size={18} />
              <span>{panel.label}</span>
            </button>
          );
        })}
      </div>
      <div className="pt-sidebar-footer">
        <div className="mb-1 flex justify-start">
          <button
            type="button"
            className="pt-collapse-btn"
            aria-label={tr("Hide sidebar")}
            title={tr("Hide sidebar")}
            onClick={props.onCollapse}
            data-testid="sidebar-collapse"
          >
            «
          </button>
        </div>
        <div className="pt-mode-radio" role="radiogroup" aria-label={tr("Interface mode")}>
          <label className="pt-radio-row">
            <input
              type="radio"
              name="pt-ui-mode"
              value="simple"
              checked={props.uiMode === "simple"}
              onChange={() => props.onSetUiMode("simple")}
              aria-label={tr("Switch to Simple mode")}
            />
            <span>{tr("Simple")}</span>
          </label>
          <label className="pt-radio-row">
            <input
              type="radio"
              name="pt-ui-mode"
              value="advanced"
              checked={props.uiMode === "advanced"}
              onChange={() => props.onSetUiMode("advanced")}
              aria-label={tr("Switch to Advanced mode")}
            />
            <span>{tr("Advanced")}</span>
          </label>
        </div>
      </div>
    </nav>
  );
}
