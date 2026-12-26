import type { TranslateFn } from "../../i18n";
import type { MonitorPreviewStatusResponse, PreferencesV1 } from "../types";
import { clearCurrentMonitorOverride, setCurrentMonitorOverride } from "./monitorColor";
import {
  PreferenceSourceBadge,
  type PreferenceSources,
  type UpdatePreferences,
} from "./shared";

export function MonitorColorPreferencesSection(props: {
  preferences: PreferencesV1;
  updatePreferences: UpdatePreferences;
  monitorPreviewStatus: MonitorPreviewStatusResponse | null;
  currentMonitorKey: string | null;
  currentMonitorOverridePath: string;
  preferenceSources: PreferenceSources;
  tr: TranslateFn;
}) {
  const { preferences, tr } = props;

  return (
    <div className="border-t border-base-300 pt-2">
      <label className="text-xs text-base-content/70">
        {tr("Monitor ICC preview")}
        <PreferenceSourceBadge source={props.preferenceSources.monitor_color_preview} tr={tr} />
        <select
          aria-label={tr("Monitor ICC preview")}
          className="mt-1 w-full"
          value={preferences.monitor_color_preview.mode}
          onChange={(event) =>
            props.updatePreferences((current) => ({
              ...current,
              monitor_color_preview: {
                ...current.monitor_color_preview,
                mode: event.target.value as PreferencesV1["monitor_color_preview"]["mode"],
              },
            }))
          }
        >
          <option value="automatic">{tr("Automatic / per-monitor")}</option>
          <option value="manual">{tr("Manual profile")}</option>
          <option value="off">{tr("Unmanaged preview")}</option>
        </select>
      </label>

      {preferences.monitor_color_preview.mode === "manual" ? (
        <div className="mt-2 flex flex-col gap-1.5">
          <label className="block text-xs text-base-content/70">
            {tr("Manual ICC path")}
            <input
              aria-label="manual-monitor-icc-path"
              className="mt-1 w-full"
              type="text"
              value={preferences.monitor_color_preview.manual_profile ?? ""}
              onChange={(event) =>
                props.updatePreferences((current) => ({
                  ...current,
                  monitor_color_preview: {
                    ...current.monitor_color_preview,
                    manual_profile: event.target.value.trim() || null,
                  },
                }))
              }
              placeholder="/path/to/display.icc"
            />
          </label>
          <div className="text-[11px] text-base-content/60">
            {tr("Relative monitor ICC paths are resolved from the app config directory.")}
          </div>
        </div>
      ) : null}

      {preferences.monitor_color_preview.mode === "automatic" ? (
        <div className="mt-2 flex flex-col gap-2">
          <div className="text-[11px] text-base-content/60">
            {tr("Current monitor: {name}", {
              name: props.monitorPreviewStatus?.current_monitor?.name ?? tr("(unknown)"),
            })}
          </div>
          <label className="text-xs text-base-content/70">
            {tr("Current monitor override")}
            <input
              aria-label={tr("Current monitor override")}
              className="mt-1 w-full"
              type="text"
              value={props.currentMonitorOverridePath}
              onChange={(event) => {
                if (!props.currentMonitorKey) return;
                props.updatePreferences((current) =>
                  setCurrentMonitorOverride(current, props.currentMonitorKey!, event.target.value)
                );
              }}
              placeholder={
                props.currentMonitorKey ? "/path/to/monitor.icc" : tr("current monitor unavailable")
              }
              disabled={!props.currentMonitorKey}
            />
          </label>
          <div className="text-[11px] text-base-content/60">
            {tr(
              "Automatic mode prefers the saved override, then checks config-dir and environment ICC hints for the active monitor."
            )}
          </div>
          {props.currentMonitorKey && props.currentMonitorOverridePath ? (
            <button
              type="button"
              onClick={() =>
                props.updatePreferences((current) =>
                  clearCurrentMonitorOverride(current, props.currentMonitorKey!)
                )
              }
            >
              {tr("Clear current monitor override")}
            </button>
          ) : null}
        </div>
      ) : null}

      {props.monitorPreviewStatus ? (
        <div className="mt-2 rounded-box border border-base-300 bg-base-200/50 p-2 text-[11px] text-base-content/70">
          <div>
            {tr("Resolved: {path}", {
              path: props.monitorPreviewStatus.resolved_profile_path ?? tr("unmanaged"),
            })}
            {props.monitorPreviewStatus.resolved_profile_description
              ? ` (${props.monitorPreviewStatus.resolved_profile_description})`
              : ""}
          </div>
          <div>{tr("Source: {source}", { source: props.monitorPreviewStatus.resolved_source })}</div>
          {props.monitorPreviewStatus.available_monitors.length > 0 ? (
            <div>
              {tr("Detected monitors: {names}", {
                names: props.monitorPreviewStatus.available_monitors
                  .map((monitor) => monitor.name)
                  .join(", "),
              })}
            </div>
          ) : null}
          {props.monitorPreviewStatus.warnings.length > 0 ? (
            <div className="mt-1.5 text-warning">
              {props.monitorPreviewStatus.warnings.map((warning, index) => (
                <div key={index}>{warning}</div>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
