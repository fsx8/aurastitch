import React from "react";
import type { ExternalEditor, ExternalToolsConfig, HandoffPreset, TrFn } from "./types";

export const PresetManagerSection = React.memo(function PresetManagerSection(props: {
  tr: TrFn;
  configPath: string;
  config: ExternalToolsConfig | null;
  onSetConfig: React.Dispatch<React.SetStateAction<ExternalToolsConfig | null>>;
  onUpdateEditor: (idx: number, patch: Partial<ExternalEditor>) => void;
  onUpdatePreset: (idx: number, patch: Partial<HandoffPreset>) => void;
  onPickEditorExecutable: (idx: number) => void;
  onPickPresetOutDir: (idx: number) => void;
  onSaveConfig: () => void;
  onOpenConfig: () => void;
}) {
  const { tr, config, onSetConfig } = props;

  return (
    <div className="as-panel">
      <div className="as-panel-body space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-sm font-semibold">{tr("Preset manager")}</div>
          <div className="flex flex-wrap gap-2">
            <button
              className="btn btn-sm"
              onClick={() =>
                onSetConfig((prev) =>
                  prev
                    ? {
                        ...prev,
                        editors: [
                          ...prev.editors,
                          {
                            id: `editor_${prev.editors.length + 1}`,
                            name: tr("New editor"),
                            executable: "",
                            args: [],
                            approved: false,
                            approved_at: null,
                            last_verified_version: null,
                            executable_sha256: null,
                          },
                        ],
                      }
                    : prev,
                )
              }
            >
              {tr("Add editor")}
            </button>
            <button
              className="btn btn-sm"
              onClick={() =>
                onSetConfig((prev) =>
                  prev
                    ? {
                        ...prev,
                        presets: [
                          ...prev.presets,
                          {
                            id: `preset_${prev.presets.length + 1}`,
                            name: tr("New preset"),
                            editor_id: null,
                            out_dir: "exports/new",
                            open: "output",
                            kind: {
                              type: "final",
                              format: "png",
                              handoff_manifest: true,
                            },
                          },
                        ],
                      }
                    : prev,
                )
              }
            >
              {tr("Add preset")}
            </button>
            <button className="btn btn-sm btn-primary" onClick={props.onSaveConfig}>
              {tr("Save config")}
            </button>
          </div>
        </div>
        <div className="text-base-content/60 font-mono text-xs">{props.configPath}</div>
        <button className="btn btn-sm btn-ghost w-fit" onClick={props.onOpenConfig}>
          {tr("Open config")}
        </button>

        {config?.editors.map((editor, idx) => (
          <div key={editor.id} className="rounded-box border-base-300 bg-base-200/50 border p-3">
            <div className="mb-3 flex justify-end">
              <button
                className="btn btn-xs btn-ghost text-error"
                onClick={() =>
                  onSetConfig((prev) =>
                    prev
                      ? {
                          ...prev,
                          editors: prev.editors.filter((_, i) => i !== idx),
                        }
                      : prev,
                  )
                }
              >
                {tr("Remove")}
              </button>
            </div>
            <div className="grid gap-2">
              <input
                className="input input-bordered input-sm w-full"
                value={editor.id}
                onChange={(e) => props.onUpdateEditor(idx, { id: e.target.value })}
                placeholder="editor_id"
              />
              <input
                className="input input-bordered input-sm w-full"
                value={editor.name}
                onChange={(e) => props.onUpdateEditor(idx, { name: e.target.value })}
                placeholder={tr("Display name")}
              />
              <div className="flex gap-2">
                <input
                  className="input input-bordered input-sm w-full"
                  value={editor.executable}
                  readOnly
                  placeholder="/path/to/editor"
                />
                <button
                  className="btn btn-outline btn-sm"
                  onClick={() => props.onPickEditorExecutable(idx)}
                >
                  {tr("Choose...")}
                </button>
              </div>
              <input
                className="input input-bordered input-sm w-full"
                value={(editor.args ?? []).join(" ")}
                onChange={(e) =>
                  props.onUpdateEditor(idx, {
                    args: e.target.value.trim() ? e.target.value.trim().split(/\s+/g) : [],
                  })
                }
                placeholder="--flag value"
              />
              <label className="label cursor-pointer justify-start gap-3 p-0 text-sm">
                <input
                  className="checkbox checkbox-sm"
                  type="checkbox"
                  checked={!!editor.approved}
                  onChange={(e) =>
                    props.onUpdateEditor(idx, {
                      approved: e.target.checked,
                      approved_at: e.target.checked ? new Date().toISOString() : null,
                    })
                  }
                />
                <span>{tr("Approve launching this editor executable")}</span>
              </label>
              <div className="rounded-box border-base-300 bg-base-100/60 text-base-content/65 border p-3 text-xs">
                <div className="text-base-content/80 font-semibold">{tr("Approval metadata")}</div>
                <div className="mt-1 break-all">
                  {tr("Executable")}: {editor.executable || tr("Not selected")}
                </div>
                <div className="mt-1 break-all">
                  {tr("Last verified version")}:{" "}
                  {editor.last_verified_version || tr("Not verified yet")}
                </div>
                <div className="mt-1 break-all">
                  SHA-256: {editor.executable_sha256 || tr("Saved approval required")}
                </div>
                <div className="mt-1">
                  {tr("Approved at")}: {editor.approved_at || tr("Not approved")}
                </div>
              </div>
            </div>
          </div>
        ))}

        {config?.presets.map((preset, idx) => (
          <div key={preset.id} className="rounded-box border-base-300 bg-base-200/50 border p-3">
            <div className="mb-3 flex justify-end">
              <button
                className="btn btn-xs btn-ghost text-error"
                onClick={() =>
                  onSetConfig((prev) =>
                    prev
                      ? {
                          ...prev,
                          presets: prev.presets.filter((_, i) => i !== idx),
                        }
                      : prev,
                  )
                }
              >
                {tr("Remove")}
              </button>
            </div>
            <div className="grid gap-2">
              <input
                className="input input-bordered input-sm w-full"
                value={preset.id}
                onChange={(e) => props.onUpdatePreset(idx, { id: e.target.value })}
                placeholder="preset_id"
              />
              <input
                className="input input-bordered input-sm w-full"
                value={preset.name}
                onChange={(e) => props.onUpdatePreset(idx, { name: e.target.value })}
                placeholder={tr("Preset name")}
              />
              <div className="flex gap-2">
                <input
                  className="input input-bordered input-sm w-full"
                  value={preset.out_dir}
                  readOnly
                  placeholder="exports/name"
                />
                <button
                  className="btn btn-outline btn-sm"
                  onClick={() => props.onPickPresetOutDir(idx)}
                >
                  {tr("Choose...")}
                </button>
              </div>
              <select
                className="select select-bordered select-sm w-full"
                value={preset.kind?.type ?? "final"}
                onChange={(e) =>
                  props.onUpdatePreset(idx, {
                    kind:
                      e.target.value === "layers"
                        ? {
                            type: "layers",
                            downscale: 1,
                            format: "tiff16",
                            layers_mode: "rgba",
                            include_masks: true,
                            include_seam: true,
                            photoshop_bridge: true,
                          }
                        : { type: "final", format: "png", handoff_manifest: true },
                  })
                }
              >
                <option value="final">{tr("Final output")}</option>
                <option value="layers">{tr("Layered export")}</option>
              </select>
              <input
                className="input input-bordered input-sm w-full"
                value={preset.kind?.format ?? ""}
                onChange={(e) =>
                  props.onUpdatePreset(idx, {
                    kind: { ...preset.kind, format: e.target.value },
                  })
                }
                placeholder={tr("Format")}
              />
              {preset.kind?.type === "layers" ? (
                <>
                  <input
                    className="input input-bordered input-sm w-full"
                    value={String(preset.kind?.downscale ?? 1)}
                    onChange={(e) => {
                      if (preset.kind?.type !== "layers") return;
                      props.onUpdatePreset(idx, {
                        kind: {
                          ...preset.kind,
                          downscale: Math.max(1, Number(e.target.value) || 1),
                        },
                      });
                    }}
                    placeholder={tr("Downscale")}
                  />
                  <input
                    className="input input-bordered input-sm w-full"
                    value={preset.kind?.layers_mode ?? "rgba"}
                    onChange={(e) => {
                      if (preset.kind?.type !== "layers") return;
                      props.onUpdatePreset(idx, {
                        kind: { ...preset.kind, layers_mode: e.target.value },
                      });
                    }}
                    placeholder={tr("Layers mode")}
                  />
                </>
              ) : null}
              <select
                className="select select-bordered select-sm w-full"
                value={preset.editor_id ?? ""}
                onChange={(e) => props.onUpdatePreset(idx, { editor_id: e.target.value || null })}
              >
                <option value="">{tr("System default app")}</option>
                {config.editors.map((editor) => (
                  <option key={editor.id} value={editor.id}>
                    {editor.name}
                  </option>
                ))}
              </select>
              <select
                className="select select-bordered select-sm w-full"
                value={preset.open}
                onChange={(e) => props.onUpdatePreset(idx, { open: e.target.value })}
              >
                <option value="output">{tr("Open output")}</option>
                <option value="dir">{tr("Open folder")}</option>
              </select>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
});
