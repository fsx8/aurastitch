import React from "react";
import type { ProjectStateResponse } from "../../../app/types";
import type { I18nVars } from "../../../i18n";
import { useAsyncErrorHandler } from "../../../lib/useAsyncErrorHandler";
import { pickSaveFile } from "../../../tauriDialogs";
import { appInvoke } from "../../runtime";
import type {
  AdaptersConfig,
  AdaptersStatusResponse,
  PluginInventoryItem,
  ProjectSelection,
  ProjectStateUpdate,
  ToolPin,
} from "./types";

export function usePluginsAdaptersController(args: {
  project: ProjectSelection;
  onUpdateState: ProjectStateUpdate;
  onError: (message: string | null) => void;
  onConfirm: (message: string) => Promise<boolean>;
  tr: (key: string, vars?: I18nVars) => string;
}) {
  const { project, onUpdateState, onError, onConfirm, tr } = args;
  const { runAsync } = useAsyncErrorHandler(onError);
  const [inventory, setInventory] = React.useState<PluginInventoryItem[]>([]);
  const [adapterStatus, setAdapterStatus] = React.useState<AdaptersStatusResponse | null>(null);
  const [draftConfig, setDraftConfig] = React.useState<AdaptersConfig | null>(null);
  const [busy, setBusy] = React.useState<string | null>(null);
  const currentBlend = project?.photometric?.blend ?? "feather";
  const currentCpgen = project?.control_point_assistant?.generator_plugin ?? "";

  const refresh = React.useCallback(async () => {
    const result = await runAsync(
      async () => {
        const [plugins, adapters] = await Promise.all([
          appInvoke<{ items: PluginInventoryItem[] }>("plugins_inventory"),
          appInvoke<AdaptersStatusResponse>("adapters_status"),
        ]);
        return { plugins, adapters };
      },
      { clear: false },
    );
    if (!result) return;
    setInventory(Array.isArray(result.plugins.items) ? result.plugins.items : []);
    setAdapterStatus(result.adapters);
    setDraftConfig(JSON.parse(JSON.stringify(result.adapters.project_config)) as AdaptersConfig);
  }, [runAsync]);

  React.useEffect(() => {
    void refresh();
  }, [currentBlend, currentCpgen, refresh]);

  const blendChoices = React.useMemo(
    () => [
      "feather",
      "multiband",
      ...inventory.filter((item) => item.kind === "blend").map((item) => item.id),
    ],
    [inventory],
  );
  const cpgenChoices = React.useMemo(
    () => ["", ...inventory.filter((item) => item.kind === "cpgen").map((item) => item.id)],
    [inventory],
  );
  const allToolIds = React.useMemo(() => {
    const ids = new Set<string>(Object.keys(draftConfig?.tools ?? {}));
    for (const item of inventory) {
      for (const toolId of item.tool_ids ?? []) ids.add(toolId);
    }
    return Array.from(ids).sort();
  }, [draftConfig, inventory]);

  const openPath = React.useCallback(
    async (path: string | null | undefined) => {
      if (!path) return;
      await runAsync(() => appInvoke("open_path", { path }), { clear: false });
    },
    [runAsync],
  );

  const saveAdaptersConfig = React.useCallback(async () => {
    if (!draftConfig) return;
    setBusy("save-config");
    try {
      const next = await runAsync(
        () =>
          appInvoke<AdaptersStatusResponse>("adapters_save_project_config", {
            config: draftConfig,
          }),
        { clear: false },
      );
      if (!next) return;
      setAdapterStatus(next);
      setDraftConfig(JSON.parse(JSON.stringify(next.project_config)) as AdaptersConfig);
      await refresh();
    } finally {
      setBusy(null);
    }
  }, [draftConfig, refresh, runAsync]);

  const exportInventorySnapshot = React.useCallback(async () => {
    const path = await pickSaveFile({
      title: tr("Export plugin inventory snapshot"),
      defaultPath: "plugin-inventory.json",
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (!path) return;
    const saved = await runAsync(
      () => appInvoke("plugins_export_inventory_snapshot", { out_path: path }),
      { clear: false },
    );
    if (saved !== null) {
      await openPath(path);
    }
  }, [openPath, runAsync, tr]);

  const changeBlend = React.useCallback(
    async (nextBlend: string) => {
      const item = inventory.find((entry) => entry.id === nextBlend);
      const warning =
        item && (!item.deterministic_ready || item.status !== "ok")
          ? `${nextBlend}: ${item.message ?? tr("adapter may be non-deterministic")}`
          : null;
      if (warning) {
        const confirmed = await onConfirm(
          `${tr("Switching adapters changes render behavior and cache keys.")}\n\n${warning}`,
        );
        if (!confirmed) return;
      }
      const nextState = await runAsync(
        () =>
          appInvoke<ProjectStateResponse>("project_set_photometric", {
            settings: { ...(project?.photometric ?? {}), blend: nextBlend },
          }),
        { clear: false },
      );
      if (nextState) onUpdateState(nextState);
    },
    [inventory, onConfirm, onUpdateState, project, runAsync, tr],
  );

  const changeCpgen = React.useCallback(
    async (nextPlugin: string) => {
      const selected = nextPlugin || "";
      const item = inventory.find((entry) => entry.id === selected);
      const warning =
        item && (!item.deterministic_ready || item.status !== "ok")
          ? `${selected}: ${item.message ?? tr("adapter may be non-deterministic")}`
          : null;
      if (warning) {
        const confirmed = await onConfirm(
          `${tr("Switching adapters changes regenerated control points.")}\n\n${warning}`,
        );
        if (!confirmed) return;
      }
      const nextState = await runAsync(
        () =>
          appInvoke<ProjectStateResponse>("project_set_control_point_assistant", {
            exclude_from_mask_red: null,
            mask_red_threshold: null,
            missing_pairs_cap: null,
            sensitivity_preset: null,
            generator_plugin: selected,
          }),
        { clear: false },
      );
      if (nextState) onUpdateState(nextState);
    },
    [inventory, onConfirm, onUpdateState, runAsync, tr],
  );

  const updateTool = React.useCallback((toolId: string, patch: Partial<ToolPin>) => {
    setDraftConfig((prev) => {
      if (!prev) return prev;
      const existing = prev.tools[toolId] ?? {
        executable: "",
        pinned_version: null,
        version_args: ["--version"],
      };
      return {
        ...prev,
        tools: {
          ...prev.tools,
          [toolId]: {
            ...existing,
            ...patch,
          },
        },
      };
    });
  }, []);

  return {
    inventory,
    adapterStatus,
    draftConfig,
    setDraftConfig,
    busy,
    blendChoices,
    cpgenChoices,
    allToolIds,
    openPath,
    saveAdaptersConfig,
    exportInventorySnapshot,
    changeBlend,
    changeCpgen,
    updateTool,
  };
}
