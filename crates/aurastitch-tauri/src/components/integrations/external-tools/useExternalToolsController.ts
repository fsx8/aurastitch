import React from "react";
import { useAsyncErrorHandler } from "../../../lib/useAsyncErrorHandler";
import { pickOpenFile, pickOpenFolder, pickSaveFile } from "../../../tauriDialogs";
import { appInvoke } from "../../runtime";
import type {
  ExternalEditor,
  ExternalToolsConfig,
  ExternalToolsConfigResponse,
  HandoffPreset,
  PhotoshopBridgeReport,
  TrFn,
} from "./types";

export function useExternalToolsController(args: {
  tr: TrFn;
  projectPath: string | null;
  onError: (message: string | null) => void;
  onProjectMutated: () => Promise<void>;
}) {
  const { tr, projectPath, onError, onProjectMutated } = args;
  const { clearError, runAsync } = useAsyncErrorHandler(onError);
  const [configPath, setConfigPath] = React.useState<string>("");
  const [config, setConfig] = React.useState<ExternalToolsConfig | null>(null);
  const [selectedPreset, setSelectedPreset] = React.useState<string>("");
  const [handoffOutDir, setHandoffOutDir] = React.useState<string>("");
  const [previewReport, setPreviewReport] = React.useState<unknown | null>(null);
  const [reimportMode, setReimportMode] = React.useState<"handoff" | "layers">("handoff");
  const [handoffManifestPath, setHandoffManifestPath] = React.useState<string>("");
  const [handoffEditedPath, setHandoffEditedPath] = React.useState<string>("");
  const [layersDir, setLayersDir] = React.useState<string>("");
  const [applyEditor, setApplyEditor] = React.useState<boolean>(false);
  const [ingestLayers, setIngestLayers] = React.useState<boolean>(true);
  const [ingestMasks, setIngestMasks] = React.useState<boolean>(true);

  const refresh = React.useCallback(async () => {
    const response = await runAsync(
      () => appInvoke<ExternalToolsConfigResponse>("external_tools_get_config"),
      { clear: false },
    );
    if (!response) return;
    setConfigPath(response.config_path);
    setConfig(response.data);
    setSelectedPreset((prev) => prev || response.data.presets[0]?.id || "");
  }, [runAsync]);

  React.useEffect(() => {
    void refresh();
  }, [refresh]);

  React.useEffect(() => {
    setPreviewReport(null);
  }, [
    reimportMode,
    handoffManifestPath,
    handoffEditedPath,
    layersDir,
    applyEditor,
    ingestLayers,
    ingestMasks,
  ]);

  const openPath = React.useCallback(
    async (path: string | null | undefined) => {
      if (!path) return;
      await runAsync(() => appInvoke("open_path", { path }), { clear: false });
    },
    [runAsync],
  );

  const updateEditor = React.useCallback((idx: number, patch: Partial<ExternalEditor>) => {
    setConfig((prev) => {
      if (!prev) return prev;
      const editors = prev.editors.slice();
      editors[idx] = { ...editors[idx], ...patch };
      return { ...prev, editors };
    });
  }, []);

  const updatePreset = React.useCallback((idx: number, patch: Partial<HandoffPreset>) => {
    setConfig((prev) => {
      if (!prev) return prev;
      const presets = prev.presets.slice();
      presets[idx] = { ...presets[idx], ...patch };
      return { ...prev, presets };
    });
  }, []);

  const pickEditorExecutable = React.useCallback(
    async (idx: number) => {
      const picked = await pickOpenFile({
        title: tr("Pick editor executable"),
        multiple: false,
      });
      if (picked[0])
        updateEditor(idx, {
          executable: picked[0],
          approved: false,
          approved_at: null,
          last_verified_version: null,
          executable_sha256: null,
        });
    },
    [tr, updateEditor],
  );

  const pickPresetOutDir = React.useCallback(
    async (idx: number) => {
      const preset = config?.presets[idx];
      const picked = await pickOpenFolder({
        title: tr("Pick preset output folder"),
        defaultPath: preset?.out_dir,
      });
      if (picked) updatePreset(idx, { out_dir: picked });
    },
    [config, tr, updatePreset],
  );

  const saveConfig = React.useCallback(async () => {
    if (!config) return;
    const response = await runAsync(
      () => appInvoke<ExternalToolsConfigResponse>("external_tools_save_config", { config }),
      { clear: false },
    );
    if (!response) return;
    setConfigPath(response.config_path);
    setConfig(response.data);
  }, [config, runAsync]);

  const runPreset = React.useCallback(
    async (dryRun: boolean) => {
      if (!selectedPreset) return;
      if (!projectPath) {
        onError(tr("Save the project before running an external-tools preset."));
        return;
      }
      await runAsync(
        () =>
          appInvoke<string>("job_start_external_tools_handoff", {
            preset: selectedPreset,
            out_dir: handoffOutDir.trim() || null,
            no_open: false,
            dry_run: dryRun,
          }),
        { clear: true },
      );
    },
    [handoffOutDir, onError, projectPath, runAsync, selectedPreset, tr],
  );

  const pickManifest = React.useCallback(async () => {
    const picked = await pickOpenFile({
      title: tr("Pick handoff manifest"),
      multiple: false,
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    if (picked[0]) setHandoffManifestPath(picked[0]);
  }, [tr]);

  const pickEdited = React.useCallback(async () => {
    const picked = await pickOpenFile({
      title: tr("Pick edited output"),
      multiple: false,
    });
    if (picked[0]) setHandoffEditedPath(picked[0]);
  }, [tr]);

  const pickLayersDir = React.useCallback(async () => {
    const picked = await runAsync(
      () =>
        appInvoke<string | null>("dialog_open_folder", {
          title: tr("Pick layers export folder"),
          default_path: layersDir || null,
        }),
      { clear: false },
    );
    if (picked) setLayersDir(picked);
  }, [layersDir, runAsync, tr]);

  const previewReimport = React.useCallback(async () => {
    if (!projectPath) {
      onError(tr("Save the project before reimporting."));
      return;
    }
    clearError();
    const report = await runAsync(() => {
      return reimportMode === "handoff"
        ? appInvoke<unknown>("roundtrip_reimport_handoff", {
            project_path: projectPath,
            manifest_path: handoffManifestPath,
            edited_path: handoffEditedPath || null,
            dry_run: true,
            apply_editor: applyEditor,
          })
        : appInvoke<unknown>("roundtrip_reimport_layers", {
            project_path: projectPath,
            layers_dir: layersDir,
            dry_run: true,
            apply_editor: applyEditor,
            ingest_layers: ingestLayers,
            ingest_masks: ingestMasks,
          });
    });
    if (report != null) setPreviewReport(report);
  }, [
    applyEditor,
    clearError,
    handoffEditedPath,
    handoffManifestPath,
    ingestLayers,
    ingestMasks,
    layersDir,
    onError,
    projectPath,
    reimportMode,
    runAsync,
    tr,
  ]);

  const applyReimport = React.useCallback(async () => {
    if (!projectPath) {
      onError(tr("Save the project before reimporting."));
      return;
    }
    clearError();
    const report = await runAsync(() => {
      return reimportMode === "handoff"
        ? appInvoke<unknown>("roundtrip_reimport_handoff", {
            project_path: projectPath,
            manifest_path: handoffManifestPath,
            edited_path: handoffEditedPath || null,
            dry_run: false,
            apply_editor: applyEditor,
          })
        : appInvoke<unknown>("roundtrip_reimport_layers", {
            project_path: projectPath,
            layers_dir: layersDir,
            dry_run: false,
            apply_editor: applyEditor,
            ingest_layers: ingestLayers,
            ingest_masks: ingestMasks,
          });
    });
    if (report == null) return;
    setPreviewReport(report);
    await onProjectMutated();
  }, [
    applyEditor,
    clearError,
    handoffEditedPath,
    handoffManifestPath,
    ingestLayers,
    ingestMasks,
    layersDir,
    onError,
    onProjectMutated,
    projectPath,
    reimportMode,
    runAsync,
    tr,
  ]);

  const exportInventoryOpenConfig = React.useCallback(async () => {
    await openPath(configPath);
  }, [configPath, openPath]);

  const exportPhotoshopBridge = React.useCallback(async () => {
    if (!layersDir) return;
    const out = await pickSaveFile({
      title: tr("Save Photoshop bridge"),
      defaultPath: `${layersDir}/photoshop_import.jsx`,
      filters: [{ name: "JSX", extensions: ["jsx"] }],
    });
    const report = await runAsync(
      () =>
        appInvoke<PhotoshopBridgeReport>("roundtrip_layers_bridge_photoshop", {
          layers_dir: layersDir,
          out_path: out || null,
        }),
      { clear: false },
    );
    if (!report) return;
    await openPath(String(report.out ?? out));
  }, [layersDir, openPath, runAsync, tr]);

  return {
    configPath,
    config,
    setConfig,
    selectedPreset,
    setSelectedPreset,
    handoffOutDir,
    setHandoffOutDir,
    previewReport,
    reimportMode,
    setReimportMode,
    handoffManifestPath,
    setHandoffManifestPath,
    handoffEditedPath,
    setHandoffEditedPath,
    layersDir,
    setLayersDir,
    applyEditor,
    setApplyEditor,
    ingestLayers,
    setIngestLayers,
    ingestMasks,
    setIngestMasks,
    updateEditor,
    updatePreset,
    saveConfig,
    runPreset,
    pickManifest,
    pickEdited,
    pickLayersDir,
    pickEditorExecutable,
    pickPresetOutDir,
    previewReimport,
    applyReimport,
    exportInventoryOpenConfig,
    exportPhotoshopBridge,
  };
}
