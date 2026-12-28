import React from "react";
import { useTr } from "../../i18n";
import type { HooksConfigFileStatusResponse, HooksPreferences } from "./hooks-settings/types";
import { useHooksSettingsController } from "./hooks-settings/useHooksSettingsController";

export function HooksSettingsPanel(props: {
  projectPath: string | null;
  hooks: HooksPreferences;
  onChange: (next: HooksPreferences) => void;
  onSave: () => Promise<void>;
  onError: (message: string | null) => void;
}) {
  const tr = useTr();
  const { projectPath, hooks, onChange, onSave, onError } = props;
  const controller = useHooksSettingsController({ projectPath, onSave, onError });

  function configCard(label: string, cfg: HooksConfigFileStatusResponse | null | undefined) {
    if (!cfg) return null;
    return (
      <div className="rounded-box border-base-300 bg-base-100 border p-3">
        <div className="text-sm font-semibold">{label}</div>
        <div className="text-base-content/70 mt-1 grid gap-1 text-xs">
          <div>{cfg.path}</div>
          <div>
            {cfg.exists ? tr("Config found") : tr("Config not found")}
            {cfg.enabled != null ? ` - ${tr("enabled")}: ${String(cfg.enabled)}` : ""}
          </div>
          {cfg.pre_hooks != null || cfg.post_hooks != null ? (
            <div>
              {tr("Hooks")}: {String(cfg.pre_hooks ?? 0)} pre / {String(cfg.post_hooks ?? 0)} post
            </div>
          ) : null}
          {cfg.error ? <div className="text-error">{cfg.error}</div> : null}
          <div className="flex flex-wrap gap-2">
            <button
              onClick={() => void controller.openPath(cfg.path)}
              className="btn btn-outline btn-xs"
            >
              {tr("Open config")}
            </button>
            {cfg.exists ? (
              <button
                onClick={() => void controller.validatePath(cfg.path)}
                disabled={controller.busy === cfg.path}
                className="btn btn-outline btn-xs"
              >
                {tr("Validate")}
              </button>
            ) : null}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="mt-3.5 grid gap-2">
      <div className="text-sm font-semibold">{tr("Automation hooks")}</div>
      <div className="text-base-content/70 grid gap-1.5 text-xs">
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={hooks.enabled}
            onChange={(e) => onChange({ ...hooks, enabled: e.target.checked })}
          />
          {tr("Enable hook execution")}
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={hooks.acknowledged_risks}
            onChange={(e) => onChange({ ...hooks, acknowledged_risks: e.target.checked })}
          />
          {tr("I understand hooks run external commands")}
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={hooks.allow_user_config}
            onChange={(e) => onChange({ ...hooks, allow_user_config: e.target.checked })}
          />
          {tr("Allow user hooks.json")}
        </label>
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            checked={hooks.allow_project_config}
            onChange={(e) => onChange({ ...hooks, allow_project_config: e.target.checked })}
          />
          {tr("Allow project hooks.json")}
        </label>
        <div className="text-base-content/60">
          {tr("Runtime")}: {controller.status?.runtime_enabled ? tr("enabled") : tr("disabled")} -{" "}
          {tr("acknowledged")}: {controller.status?.acknowledged_risks ? tr("yes") : tr("no")}
        </div>
      </div>

      {configCard(tr("User config"), controller.status?.user ?? null)}
      {configCard(tr("Project config"), controller.status?.project ?? null)}

      <div className="rounded-box border-base-300 bg-base-100 border p-3">
        <div className="text-sm font-semibold">{tr("Test hooks")}</div>
        <div className="mt-1.5 flex flex-wrap items-center gap-2">
          <select
            value={controller.stage}
            onChange={(e) => controller.setStage(e.target.value as "pre" | "post")}
            className="select select-bordered select-xs"
          >
            <option value="pre">{tr("Pre stage")}</option>
            <option value="post">{tr("Post stage")}</option>
          </select>
          <button
            onClick={() => void controller.previewTest()}
            disabled={controller.busy === "preview"}
            className="btn btn-outline btn-xs"
          >
            {tr("Preview test")}
          </button>
          <button
            onClick={() => void controller.runTest()}
            disabled={controller.busy === "run"}
            className="btn btn-outline btn-xs"
          >
            {tr("Run synthetic test")}
          </button>
        </div>
        {controller.preview ? (
          <pre className="border-base-300 bg-base-200 mt-2 mb-0 max-h-[180px] overflow-auto rounded-lg border p-2 text-[10px] whitespace-pre-wrap">
            {JSON.stringify(controller.preview, null, 2)}
          </pre>
        ) : null}
      </div>

      {controller.validation ? (
        <div className="rounded-box border-base-300 bg-base-100 border p-3">
          <div className="text-sm font-semibold">{tr("Validation result")}</div>
          <pre className="border-base-300 bg-base-200 mt-2 mb-0 max-h-[180px] overflow-auto rounded-lg border p-2 text-[10px] whitespace-pre-wrap">
            {JSON.stringify(controller.validation, null, 2)}
          </pre>
        </div>
      ) : null}
    </div>
  );
}
