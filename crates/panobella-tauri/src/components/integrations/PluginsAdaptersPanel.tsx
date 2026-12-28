import React from "react";
import { useTr } from "../../i18n";
import type { ProjectSelection } from "./plugins-adapters/types";
import { usePluginsAdaptersController } from "./plugins-adapters/usePluginsAdaptersController";

export function PluginsAdaptersPanel(props: {
  project: ProjectSelection;
  onUpdateState: (state: import("../../app/types").ProjectStateResponse) => void;
  onError: (message: string | null) => void;
  onConfirm: (message: string) => Promise<boolean>;
}) {
  const tr = useTr();
  const controller = usePluginsAdaptersController({
    project: props.project,
    onUpdateState: props.onUpdateState,
    onError: props.onError,
    onConfirm: props.onConfirm,
    tr,
  });

  return (
    <div className="mt-3.5 grid gap-2">
      <div className="text-sm font-semibold">{tr("Plugins & adapters")}</div>

      <div className="rounded-box border-base-300 bg-base-100 grid gap-2 border p-3">
        <div className="text-sm font-semibold">{tr("Project selection")}</div>
        <label className="text-base-content/70 text-xs">
          {tr("Blend adapter")}
          <select
            value={props.project?.photometric?.blend ?? "feather"}
            onChange={(e) => void controller.changeBlend(e.target.value)}
            className="select select-bordered select-sm mt-1 w-full"
          >
            {controller.blendChoices.map((choice) => (
              <option key={choice} value={choice}>
                {choice}
              </option>
            ))}
          </select>
        </label>
        <label className="text-base-content/70 text-xs">
          {tr("CP generator adapter")}
          <select
            value={props.project?.control_point_assistant?.generator_plugin ?? ""}
            onChange={(e) => void controller.changeCpgen(e.target.value)}
            className="select select-bordered select-sm mt-1 w-full"
          >
            {controller.cpgenChoices.map((choice) => (
              <option key={choice || "builtin"} value={choice}>
                {choice || tr("Built-in deterministic")}
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="rounded-box border-base-300 bg-base-100 grid gap-2 border p-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="text-sm font-semibold">{tr("Adapter tool pins")}</div>
          <button
            onClick={() => void controller.exportInventorySnapshot()}
            className="btn btn-outline btn-xs"
          >
            {tr("Export inventory snapshot")}
          </button>
        </div>
        <label className="text-base-content/70 flex items-center gap-2 text-xs">
          <input
            type="checkbox"
            checked={!!controller.draftConfig?.allow_nondeterministic}
            onChange={(e) =>
              controller.setDraftConfig((prev) =>
                prev ? { ...prev, allow_nondeterministic: e.target.checked } : prev,
              )
            }
          />
          {tr("Allow non-deterministic external adapters")}
        </label>
        <div className="text-base-content/70 text-xs">
          {tr(
            "These settings are yours and apply to every project. A project can require a tool version, but it cannot choose which program runs.",
          )}
        </div>
        <div className="text-base-content/60 text-[10px]">
          {controller.adapterStatus?.user_config_path}
        </div>
        {controller.adapterStatus?.project_config_path ? (
          <div className="text-base-content/60 text-[10px]">
            {controller.adapterStatus.project_config_path}
          </div>
        ) : null}
        {controller.adapterStatus?.ignored_project_settings?.length ? (
          <div role="status" className="text-warning grid gap-0.5 text-xs">
            <div className="font-semibold">
              {tr("Settings of this project that are not applied")}
            </div>
            {controller.adapterStatus.ignored_project_settings.map((message) => (
              <div key={message}>{message}</div>
            ))}
          </div>
        ) : null}
        <div className="flex flex-wrap gap-2">
          <button
            onClick={() => {
              if (controller.adapterStatus?.user_config_path)
                void controller.openPath(controller.adapterStatus.user_config_path);
            }}
            className="btn btn-outline btn-xs"
          >
            {tr("Open user adapters config")}
          </button>
          {controller.adapterStatus?.project_config_path ? (
            <button
              onClick={() => {
                if (controller.adapterStatus?.project_config_path)
                  void controller.openPath(controller.adapterStatus.project_config_path);
              }}
              className="btn btn-outline btn-xs"
            >
              {tr("Open project adapters config")}
            </button>
          ) : null}
          <button
            onClick={() => void controller.saveAdaptersConfig()}
            disabled={!controller.draftConfig || controller.busy === "save-config"}
            className="btn btn-outline btn-xs"
          >
            {tr("Save adapter pins")}
          </button>
        </div>
        {controller.allToolIds.map((toolId) => {
          const tool = controller.draftConfig?.tools?.[toolId] ?? {
            executable: "",
            pinned_version: null,
            version_args: ["--version"],
          };
          return (
            <div
              key={toolId}
              className="rounded-box border-base-300 bg-base-200/70 grid gap-1.5 border p-2"
            >
              <div className="text-xs font-semibold">{toolId}</div>
              <input
                value={tool.executable ?? ""}
                onChange={(e) => controller.updateTool(toolId, { executable: e.target.value })}
                placeholder="/usr/bin/tool"
                className="input input-bordered input-xs"
              />
              <input
                value={tool.pinned_version ?? ""}
                onChange={(e) =>
                  controller.updateTool(toolId, { pinned_version: e.target.value || null })
                }
                placeholder={tr("Pinned version")}
                className="input input-bordered input-xs"
              />
              <input
                value={(tool.version_args ?? []).join(" ")}
                onChange={(e) =>
                  controller.updateTool(toolId, {
                    version_args: e.target.value.trim() ? e.target.value.trim().split(/\s+/g) : [],
                  })
                }
                placeholder="--version"
                className="input input-bordered input-xs"
              />
              {controller.adapterStatus?.project_versions?.[toolId] ? (
                <div className="text-base-content/70 text-[10px]">
                  {tr("This project requires version {version}", {
                    version: controller.adapterStatus.project_versions[toolId],
                  })}
                </div>
              ) : null}
            </div>
          );
        })}
      </div>

      <div className="rounded-box border-base-300 bg-base-100 grid gap-2 border p-2">
        <div className="text-base-content text-sm font-semibold">
          {tr("Installed plugins / adapters")}
        </div>
        {controller.inventory.map((item) => (
          <div
            key={`${item.kind}:${item.id}`}
            className="rounded-box border-base-300 bg-base-200/60 grid gap-1 border p-2"
          >
            <div className="text-base-content text-[11px] font-bold">
              {item.kind} - {item.id}
            </div>
            <div
              className={
                item.status === "ok"
                  ? "text-success text-[10px]"
                  : item.status === "warning"
                    ? "text-warning text-[10px]"
                    : "text-error text-[10px]"
              }
            >
              {item.available ? tr("available") : tr("unavailable")} -{" "}
              {item.deterministic_ready
                ? tr("deterministic ready")
                : tr("needs pin / verification")}
              {item.selected_by_project ? ` - ${tr("selected by project")}` : ""}
            </div>
            {item.message ? (
              <div className="text-base-content/70 text-[10px]">{item.message}</div>
            ) : null}
            {item.capabilities?.length ? (
              <div className="text-base-content/70 text-[10px]">{item.capabilities.join(", ")}</div>
            ) : null}
            {item.tool_statuses?.length ? (
              <div className="mt-0.5 grid gap-0.5">
                {item.tool_statuses.map((tool) => (
                  <div key={tool.tool_id} className="text-base-content/60 text-[10px]">
                    {tool.tool_id}: {tool.verified ? tr("verified") : tr("unverified")}
                    {tool.pinned_version ? ` - ${tr("pinned")} ${tool.pinned_version}` : ""}
                    {tool.reported_version ? ` - ${tr("reported")} ${tool.reported_version}` : ""}
                    {tool.message ? ` - ${tool.message}` : ""}
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        ))}
      </div>
    </div>
  );
}
