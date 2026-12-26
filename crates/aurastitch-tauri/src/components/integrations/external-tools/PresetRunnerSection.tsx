import React from "react";
import type { ExternalToolsConfig, TrFn } from "./types";

export const PresetRunnerSection = React.memo(function PresetRunnerSection(props: {
  tr: TrFn;
  config: ExternalToolsConfig | null;
  selectedPreset: string;
  setSelectedPreset: (value: string) => void;
  handoffOutDir: string;
  setHandoffOutDir: (value: string) => void;
  onRunPreset: (dryRun: boolean) => void;
}) {
  return (
    <div className="as-panel">
      <div className="as-panel-body space-y-3">
        <div className="text-sm font-semibold">{props.tr("Run handoff preset")}</div>
        <select
          className="select select-bordered select-sm w-full max-w-xl"
          value={props.selectedPreset}
          onChange={(e) => props.setSelectedPreset(e.target.value)}
        >
          {(props.config?.presets ?? []).map((preset) => (
            <option key={preset.id} value={preset.id}>
              {preset.name}
            </option>
          ))}
        </select>
        <input
          className="input input-bordered input-sm w-full max-w-xl"
          value={props.handoffOutDir}
          onChange={(e) => props.setHandoffOutDir(e.target.value)}
          placeholder={props.tr("Optional output folder override")}
        />
        <div className="flex flex-wrap gap-2">
          <button
            className="btn btn-sm btn-outline"
            onClick={() => props.onRunPreset(true)}
          >
            {props.tr("Dry run preset")}
          </button>
          <button
            className="btn btn-sm btn-primary"
            onClick={() => props.onRunPreset(false)}
          >
            {props.tr("Run preset")}
          </button>
        </div>
      </div>
    </div>
  );
});
