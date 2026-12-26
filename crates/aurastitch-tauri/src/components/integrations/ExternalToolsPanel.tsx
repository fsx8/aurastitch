import React from "react";
import { useTr } from "../../i18n";
import { PresetManagerSection } from "./external-tools/PresetManagerSection";
import { PresetRunnerSection } from "./external-tools/PresetRunnerSection";
import { ReimportWizardSection } from "./external-tools/ReimportWizardSection";
import { useExternalToolsController } from "./external-tools/useExternalToolsController";

export function ExternalToolsPanel(props: {
  projectPath: string | null;
  onError: (message: string | null) => void;
  onProjectMutated: () => Promise<void>;
}) {
  const tr = useTr();
  const controller = useExternalToolsController({
    tr,
    projectPath: props.projectPath,
    onError: props.onError,
    onProjectMutated: props.onProjectMutated,
  });

  const canApplyReimport = controller.previewReport != null;

  return (
    <div className="mt-4 grid gap-4">
      <div className="as-kicker">{tr("External editor roundtrip")}</div>

      <PresetManagerSection
        tr={tr}
        configPath={controller.configPath}
        config={controller.config}
        onSetConfig={controller.setConfig}
        onUpdateEditor={controller.updateEditor}
        onUpdatePreset={controller.updatePreset}
        onPickEditorExecutable={controller.pickEditorExecutable}
        onPickPresetOutDir={controller.pickPresetOutDir}
        onSaveConfig={() => void controller.saveConfig()}
        onOpenConfig={() => void controller.exportInventoryOpenConfig()}
      />

      <PresetRunnerSection
        tr={tr}
        config={controller.config}
        selectedPreset={controller.selectedPreset}
        setSelectedPreset={controller.setSelectedPreset}
        handoffOutDir={controller.handoffOutDir}
        setHandoffOutDir={controller.setHandoffOutDir}
        onRunPreset={(dryRun) => void controller.runPreset(dryRun)}
      />

      <ReimportWizardSection
        tr={tr}
        reimportMode={controller.reimportMode}
        setReimportMode={controller.setReimportMode}
        handoffManifestPath={controller.handoffManifestPath}
        setHandoffManifestPath={controller.setHandoffManifestPath}
        handoffEditedPath={controller.handoffEditedPath}
        setHandoffEditedPath={controller.setHandoffEditedPath}
        layersDir={controller.layersDir}
        setLayersDir={controller.setLayersDir}
        applyEditor={controller.applyEditor}
        setApplyEditor={controller.setApplyEditor}
        ingestLayers={controller.ingestLayers}
        setIngestLayers={controller.setIngestLayers}
        ingestMasks={controller.ingestMasks}
        setIngestMasks={controller.setIngestMasks}
        canApplyReimport={canApplyReimport}
        previewReport={controller.previewReport}
        onPickManifest={() => void controller.pickManifest()}
        onPickEdited={() => void controller.pickEdited()}
        onPickLayersDir={() => void controller.pickLayersDir()}
        onExportPhotoshopBridge={() => void controller.exportPhotoshopBridge()}
        onPreviewReimport={() => void controller.previewReimport()}
        onApplyReimport={() => void controller.applyReimport()}
      />
    </div>
  );
}
