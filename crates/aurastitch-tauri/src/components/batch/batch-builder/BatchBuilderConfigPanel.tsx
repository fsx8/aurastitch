import React from "react";
import type {
  GroupingConfigV1,
  GroupingPreset,
  TrFn,
} from "./types";

export function BatchBuilderConfigPanel(props: {
  tr: TrFn;
  inputDir: string;
  setInputDir: (value: string) => void;
  pattern: string;
  setPattern: (value: string) => void;
  recursive: boolean;
  setRecursive: (value: boolean) => void;
  cfg: GroupingConfigV1;
  setCfg: React.Dispatch<React.SetStateAction<GroupingConfigV1>>;
  presetName: string;
  setPresetName: (value: string) => void;
  presets: GroupingPreset[];
  onChooseFolder: () => void;
  onPreviewGrouping: () => void;
  onSavePreset: () => void;
  onLoadPreset: (name: string) => void;
  onClearPresets: () => void;
}) {
  const { tr, cfg, setCfg } = props;

  return (
    <div className="as-panel mt-3">
      <div className="as-panel-body">
        <div className="grid gap-3 lg:grid-cols-2">
          <label className="as-field">
            {tr("Input folder")}
            <input
              className="input input-bordered input-sm w-full"
              value={props.inputDir}
              onChange={(e) => props.setInputDir(e.target.value)}
              placeholder={tr("/path/to/folder")}
            />
          </label>
          <label className="as-field">
            {tr("Pattern")}
            <input
              className="input input-bordered input-sm w-full"
              value={props.pattern}
              onChange={(e) => props.setPattern(e.target.value)}
              placeholder="*.jpg"
            />
          </label>
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <label className="label cursor-pointer justify-start gap-3 p-0">
            <input
              className="checkbox checkbox-sm"
              type="checkbox"
              checked={props.recursive}
              onChange={(e) => props.setRecursive(e.target.checked)}
            />
            <span className="label-text text-sm text-base-content/80">
              {tr("Recursive")}
            </span>
          </label>
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Mode")}
            <select
              className="select select-bordered select-sm"
              value={cfg.mode}
              onChange={(e) => setCfg({ ...cfg, mode: e.target.value })}
              aria-label="grouping-mode"
            >
              <option value="exif_time">EXIF-time</option>
              <option value="multi_camera_subdir">Multi-camera (subdir)</option>
              <option value="multi_camera_filename_prefix">
                Multi-camera (filename prefix)
              </option>
            </select>
          </label>
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Min images")}
            <input
              className="input input-bordered input-sm w-20"
              type="number"
              value={cfg.min_images}
              onChange={(e) =>
                setCfg({ ...cfg, min_images: Number(e.target.value || 0) })
              }
            />
          </label>
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Pano gap (s)")}
            <input
              className="input input-bordered input-sm w-24"
              type="number"
              value={cfg.pano_gap_seconds}
              onChange={(e) =>
                setCfg({ ...cfg, pano_gap_seconds: Number(e.target.value || 0) })
              }
            />
          </label>
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Clock drift (s)")}
            <input
              className="input input-bordered input-sm w-24"
              type="number"
              value={cfg.clock_drift_seconds}
              onChange={(e) =>
                setCfg({
                  ...cfg,
                  clock_drift_seconds: Number(e.target.value || 0),
                })
              }
            />
          </label>
          <label
            className="flex items-center gap-2 whitespace-nowrap text-sm text-base-content/80"
            title={tr(
              "RFC3339 timestamps keep their embedded timezone offsets. Timestamps without an offset use the selected naive-time handling above."
            )}
          >
            {tr("Naive timestamps")}
            <select
              className="select select-bordered select-sm"
              value={cfg.naive_time_zone}
              onChange={(e) => setCfg({ ...cfg, naive_time_zone: e.target.value })}
              aria-label="naive-time-zone"
            >
              <option value="utc">UTC</option>
              <option value="local">System local</option>
            </select>
          </label>
        </div>
        {cfg.mode === "multi_camera_filename_prefix" ? (
          <div className="mt-3 grid gap-3 lg:grid-cols-2">
            <label className="as-field">
              {tr("Filename prefix delimiters")}
              <input
                className="input input-bordered input-sm w-full"
                value={cfg.filename_prefix_delimiters}
                onChange={(e) =>
                  setCfg({ ...cfg, filename_prefix_delimiters: e.target.value })
                }
              />
            </label>
            <label className="as-field">
              {tr("Anchor slot")}
              <input
                className="input input-bordered input-sm w-full"
                value={cfg.anchor_slot ?? ""}
                onChange={(e) =>
                  setCfg({
                    ...cfg,
                    anchor_slot: e.target.value.trim() ? e.target.value : null,
                  })
                }
                placeholder={tr("e.g. camA")}
              />
            </label>
          </div>
        ) : null}
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Bracket size override")}
            <input
              className="input input-bordered input-sm w-28"
              type="number"
              value={cfg.bracket_size_override ?? ""}
              onChange={(e) => {
                const v = e.target.value.trim();
                setCfg({ ...cfg, bracket_size_override: v ? Number(v) : null });
              }}
              placeholder={tr("(auto)")}
            />
          </label>
          <label className="flex items-center gap-2 text-sm text-base-content/80">
            {tr("Bracket span (s)")}
            <input
              className="input input-bordered input-sm w-28"
              type="number"
              value={cfg.bracket_span_seconds}
              onChange={(e) =>
                setCfg({
                  ...cfg,
                  bracket_span_seconds: Number(e.target.value || 0),
                })
              }
            />
          </label>
        </div>

        <div className="mt-4 border-t border-base-300 pt-4">
          <div className="text-sm font-semibold">{tr("Presets")}</div>
          <div className="mt-3 flex flex-wrap items-center gap-2">
            <input
              aria-label="preset-name"
              className="input input-bordered input-sm w-full max-w-xs"
              value={props.presetName}
              onChange={(e) => props.setPresetName(e.target.value)}
              placeholder={tr("Preset name")}
            />
            <button className="btn btn-sm" onClick={props.onSavePreset} aria-label="preset-save">
              {tr("Save")}
            </button>
            <select
              className="select select-bordered select-sm min-w-56"
              aria-label="preset-load"
              value={""}
              onChange={(e) => {
                if (e.target.value) props.onLoadPreset(e.target.value);
              }}
            >
              <option value="">
                {props.presets.length ? tr("Load preset…") : tr("(no presets)")}
              </option>
              {props.presets.map((preset) => (
                <option key={preset.name} value={preset.name}>
                  {preset.name}
                </option>
              ))}
            </select>
            <button
              className="btn btn-sm btn-ghost"
              disabled={props.presets.length === 0}
              onClick={props.onClearPresets}
              aria-label="preset-clear"
            >
              {tr("Clear")}
            </button>
          </div>
        </div>

        <div className="mt-4 flex flex-wrap items-start justify-end gap-3">
          <div className="flex flex-wrap gap-2">
            <button className="btn btn-sm" onClick={props.onChooseFolder}>
              {tr("Choose folder")}
            </button>
            <button className="btn btn-sm btn-primary" onClick={props.onPreviewGrouping}>
              {tr("Preview grouping")}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
