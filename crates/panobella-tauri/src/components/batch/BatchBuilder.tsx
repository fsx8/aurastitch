import React from "react";
import { useTr } from "../../i18n";
import { appInvoke } from "../runtime";
import { BatchBuilderConfigPanel } from "./batch-builder/BatchBuilderConfigPanel";
import { BatchBuilderCreatePanel } from "./batch-builder/BatchBuilderCreatePanel";
import { BatchBuilderDiagnosticsPanel } from "./batch-builder/BatchBuilderDiagnosticsPanel";
import { BatchBuilderGroupDetailPanel } from "./batch-builder/BatchBuilderGroupDetailPanel";
import { BatchBuilderManifestPanel } from "./batch-builder/BatchBuilderManifestPanel";
import { BatchBuilderPreviewSidebar } from "./batch-builder/BatchBuilderPreviewSidebar";
import { BatchBuilderUnassignedPanel } from "./batch-builder/BatchBuilderUnassignedPanel";
import type {
  BuilderPlan,
  CreateResp,
  GroupingConfigV1,
  GroupingManifestV1,
  GroupingPreset,
} from "./batch-builder/types";
import {
  clone,
  defaultConfig,
  errorMessage,
  loadPresets,
  normalizeManifest,
} from "./batch-builder/utils";

export function BatchBuilder() {
  const tr = useTr();
  const [inputDir, setInputDir] = React.useState<string>("");
  const [pattern, setPattern] = React.useState<string>("*.jpg");
  const [recursive, setRecursive] = React.useState<boolean>(true);
  const [cfg, setCfg] = React.useState<GroupingConfigV1>(() => defaultConfig());
  const [plan, setPlan] = React.useState<BuilderPlan | null>(null);
  const [selectedGroupId, setSelectedGroupId] = React.useState<string | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [outputStatus, setOutputStatus] = React.useState<string | null>(null);
  const [presetName, setPresetName] = React.useState<string>("");
  const [presets, setPresets] = React.useState<GroupingPreset[]>([]);
  const [assignmentSlots, setAssignmentSlots] = React.useState<Record<string, string>>({});

  React.useEffect(() => {
    const raw = localStorage.getItem("as_batch_builder_presets_v1");
    setPresets(loadPresets(raw));
  }, []);

  function persistPresets(next: GroupingPreset[]) {
    setPresets(next);
    try {
      localStorage.setItem("as_batch_builder_presets_v1", JSON.stringify(next));
    } catch {
      // ignore
    }
  }

  const manifest = plan?.manifest ?? null;
  const selectedGroup = React.useMemo(() => {
    if (!manifest || !selectedGroupId) return null;
    return manifest.groups.find((g) => g.id === selectedGroupId) ?? null;
  }, [manifest, selectedGroupId]);

  async function runPlan() {
    setError(null);
    setOutputStatus(null);
    if (!inputDir.trim()) {
      setError(tr("Input folder is required"));
      return;
    }
    const res = await appInvoke<BuilderPlan>("batch_builder_plan", {
      input_dir: inputDir,
      pattern,
      recursive,
      config: cfg,
    });
    res.manifest = normalizeManifest(res.manifest);
    setPlan(res);
    setSelectedGroupId(res.manifest.groups[0]?.id ?? null);
    setAssignmentSlots({});
  }

  function updateManifest(mutator: (m: GroupingManifestV1) => void) {
    if (!plan) return;
    const next = clone(plan);
    const previousSelectedGroupId = selectedGroupId;
    const previousSelectedIndex = previousSelectedGroupId
      ? next.manifest.groups.findIndex((group) => group.id === previousSelectedGroupId)
      : -1;
    mutator(next.manifest);
    next.manifest = normalizeManifest(next.manifest);
    setPlan(next);
    if (previousSelectedGroupId) {
      const nextSelected =
        next.manifest.groups.find((group) => group.id === previousSelectedGroupId) ??
        (previousSelectedIndex >= 0
          ? next.manifest.groups[Math.min(previousSelectedIndex, next.manifest.groups.length - 1)]
          : null) ??
        next.manifest.groups[0] ??
        null;
      setSelectedGroupId(nextSelected?.id ?? null);
    }
  }

  async function chooseFolder() {
    setError(null);
    try {
      const picked = await appInvoke<string | null>("dialog_open_folder", {
        title: tr("Choose input folder"),
        default_path: inputDir || null,
      });
      if (!picked) return;
      setInputDir(picked);
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }

  async function exportManifest() {
    if (!plan) return;
    setError(null);
    try {
      const path = await appInvoke<string | null>("dialog_save_file", {
        title: tr("Export manifest"),
        default_path: null,
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      if (!path) return;
      await appInvoke("batch_builder_manifest_write", {
        manifest_path: path,
        manifest: plan.manifest,
      });
      setOutputStatus(tr("Exported manifest: {path}", { path }));
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }

  async function importManifest() {
    setError(null);
    try {
      const picked = await appInvoke<string[]>("dialog_open_files", {
        title: tr("Import manifest"),
        multiple: false,
        filters: [{ name: "JSON", extensions: ["json"] }],
      });
      const path = picked[0] ?? null;
      if (!path) return;
      const result = await appInvoke<BuilderPlan>("batch_builder_manifest_read", {
        manifest_path: path,
        input_dir: inputDir,
      });
      result.manifest = normalizeManifest(result.manifest);
      setPlan(result);
      setSelectedGroupId(result.manifest.groups[0]?.id ?? null);
      setAssignmentSlots({});
      setOutputStatus(tr("Imported manifest: {path}", { path }));
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }

  async function buildBatchQueue() {
    if (!manifest) return;
    setError(null);
    setOutputStatus(null);
    try {
      const templatePicked = await appInvoke<string[]>("dialog_open_files", {
        title: tr("Choose template"),
        multiple: false,
        filters: [{ name: "Template", extensions: ["json"] }],
      });
      const template = templatePicked[0] ?? null;
      if (!template) return;
      const outDir = await appInvoke<string | null>("dialog_open_folder", {
        title: tr("Choose output folder"),
        default_path: null,
      });
      if (!outDir) return;
      const statePath = await appInvoke<string | null>("dialog_save_file", {
        title: tr("Save batch queue"),
        default_path: `${outDir}/batch_state.json`,
        filters: [{ name: "Batch list", extensions: ["json"] }],
      });
      if (!statePath) return;

      const response = await appInvoke<CreateResp>("batch_builder_create_batch_list", {
        input_dir: inputDir,
        template_path: template,
        output_dir: outDir,
        state_path: statePath,
        manifest,
      });
      setOutputStatus(
        tr("Built {jobs} jobs. Batch queue: {path}", {
          jobs: response.jobs,
          path: response.state_path,
        }),
      );
    } catch (error: unknown) {
      setError(errorMessage(error));
    }
  }

  return (
    <div className="as-utility-surface">
      {error ? (
        <pre className="as-status-note as-status-error mt-3 whitespace-pre-wrap">{error}</pre>
      ) : null}
      {outputStatus ? (
        <div className="as-status-note as-status-success mt-3">{outputStatus}</div>
      ) : null}

      <BatchBuilderConfigPanel
        tr={tr}
        inputDir={inputDir}
        setInputDir={setInputDir}
        pattern={pattern}
        setPattern={setPattern}
        recursive={recursive}
        setRecursive={setRecursive}
        cfg={cfg}
        setCfg={setCfg}
        presetName={presetName}
        setPresetName={setPresetName}
        presets={presets}
        onChooseFolder={() => void chooseFolder()}
        onPreviewGrouping={() => void runPlan()}
        onSavePreset={() => {
          const name = presetName.trim();
          if (!name) return;
          const next = presets.filter((preset) => preset.name !== name);
          next.unshift({ name, config: cfg });
          persistPresets(next);
          setPresetName("");
        }}
        onLoadPreset={(name) => {
          const preset = presets.find((entry) => entry.name === name);
          if (preset) setCfg(preset.config);
        }}
        onClearPresets={() => persistPresets([])}
      />

      {plan ? (
        <div className="mt-3 grid gap-3 xl:grid-cols-[minmax(240px,360px)_1fr]">
          <BatchBuilderPreviewSidebar
            tr={tr}
            plan={plan}
            selectedGroupId={selectedGroupId}
            onSelectGroup={setSelectedGroupId}
          />

          <div>
            <BatchBuilderManifestPanel
              tr={tr}
              onExport={() => void exportManifest()}
              onImport={() => void importManifest()}
            />

            {manifest ? (
              <div className="mt-3 grid gap-3 xl:grid-cols-2">
                <BatchBuilderGroupDetailPanel
                  tr={tr}
                  selectedGroup={selectedGroup}
                  onUpdateManifest={updateManifest}
                />

                <BatchBuilderUnassignedPanel
                  tr={tr}
                  manifest={manifest}
                  selectedGroup={selectedGroup}
                  assignmentSlots={assignmentSlots}
                  setAssignmentSlots={setAssignmentSlots}
                  onUpdateManifest={updateManifest}
                />
              </div>
            ) : null}

            <BatchBuilderCreatePanel tr={tr} onCreate={() => void buildBatchQueue()} />

            <BatchBuilderDiagnosticsPanel tr={tr} plan={plan} selectedGroupId={selectedGroupId} />
          </div>
        </div>
      ) : null}
    </div>
  );
}
