import React from "react";
import { useProjectStateActions } from "../../app/hooks/useProjectStateActions";
import { CachePreferencesSection } from "../../app/preferences-panel/CachePreferencesSection";
import type { PreferenceSources, UpdatePreferences } from "../../app/preferences-panel/shared";
import { appInvoke } from "../../app/runtime";
import { useAppStore } from "../../app/store";
import type {
  MetadataFixPreviewResponse,
  PreferencesV1,
  ProjectStateResponse,
} from "../../app/types";
import { DiagnosticsCenter } from "../../components/diagnostics/DiagnosticsCenter";
import { useDialogs } from "../../components/dialogs/useDialogs";
import { ExternalToolsPanel } from "../../components/integrations/ExternalToolsPanel";
import { HooksSettingsPanel } from "../../components/integrations/HooksSettingsPanel";
import { PluginsAdaptersPanel } from "../../components/integrations/PluginsAdaptersPanel";
import { JobCenter, type JobDetail } from "../../components/JobCenter";
import { HELP_REGISTRY, type HelpId } from "../../help/registry";
import { useTr } from "../../i18n";
import { pickOpenFile } from "../../tauriDialogs";
import {
  PANOBELLA_DIALOG_FRAMES,
  PANOBELLA_DIALOG_IDS,
  type PanobellaDialogId,
} from "../shell/panobellaDialogs";
import { PtButton } from "../widgets/PtButton";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";
import { MetadataFixPanel } from "./MetadataFixPanel";

/**
 * Tools ▸ Panobella dialog hosts: each extension-tool
 * panel renders unchanged inside a modal dialog opened from its menu entry —
 * no top-level workspace remains. The dialogs live in the floating PtWindow
 * layer with fixed frames (like the other utility windows) and are opened
 * through the `tools.*` command ids; `AppStoreState.panobellaDialogsOpen` carries
 * the open flags.
 *
 * The integration panels keep their own containers (project/hook state); the
 * Preferences dialog's interim "Panobella extras" section reuses the same
 * containers from here (E6 interim retired — these dialogs are the home).
 */

export function PanobellaDialogsLayer() {
  const panobellaDialogsOpen = useAppStore((store) => store.panobellaDialogsOpen);
  const setPanobellaDialogOpen = useAppStore((store) => store.setPanobellaDialogOpen);
  const [z, setZ] = React.useState(70);
  const raise = () => setZ((current) => current + 1);

  return (
    <>
      {PANOBELLA_DIALOG_IDS.filter((id) => panobellaDialogsOpen[id]).map((id) => (
        <PanobellaDialog
          key={id}
          id={id}
          z={z}
          onFocus={raise}
          onClose={() => setPanobellaDialogOpen(id, false)}
        />
      ))}
    </>
  );
}

function PanobellaDialog(props: {
  id: PanobellaDialogId;
  z: number;
  onFocus: () => void;
  onClose: () => void;
}) {
  const tr = useTr();
  const titles: Record<PanobellaDialogId, string> = {
    job_history: tr("Job History"),
    diagnostics: tr("Diagnostics"),
    external_tools: tr("External Tools"),
    hooks: tr("Hooks"),
    plugins_adapters: tr("Plugins & Adapters"),
    cache: tr("Cache"),
    fix_output_metadata: tr("Fix Output Metadata"),
  };
  const frame = { ...PANOBELLA_DIALOG_FRAMES[props.id], z: props.z, open: true };
  const windowProps: Pick<PtWindowProps, "topZ" | "onFocus" | "onClose" | "onMove" | "onResize"> = {
    topZ: props.z,
    onFocus: props.onFocus,
    onClose: props.onClose,
    onMove: () => {},
    onResize: () => {},
  };
  return (
    <PtWindow id={`panobella-${props.id}`} title={titles[props.id]} frame={frame} {...windowProps}>
      <div className="max-h-[52vh] overflow-auto pr-1">
        {props.id === "job_history" ? <JobHistoryDialogBody /> : null}
        {props.id === "diagnostics" ? <DiagnosticsDialogBody /> : null}
        {props.id === "external_tools" ? <ExternalToolsDialogBody /> : null}
        {props.id === "hooks" ? <HooksSettingsPanelContainer /> : null}
        {props.id === "plugins_adapters" ? <PluginsAdaptersPanelContainer /> : null}
        {props.id === "cache" ? <CacheDialogBody /> : null}
        {props.id === "fix_output_metadata" ? <FixOutputMetadataDialogBody /> : null}
      </div>
    </PtWindow>
  );
}

/** Job History = JobCenter content + logs: the job list with select/cancel
 * and the selected job's detail (logs, result, open actions). */
function JobHistoryDialogBody() {
  const jobs = useAppStore((store) => store.jobs);
  const selectedJobId = useAppStore((store) => store.selectedJobId);
  const selectedJobDetail = useAppStore((store) => store.selectedJobDetail);
  const setSelectedJobId = useAppStore((store) => store.setSelectedJobId);
  const setSelectedJobDetail = useAppStore((store) => store.setSelectedJobDetail);

  const selectJob = async (jobId: string) => {
    setSelectedJobId(jobId);
    try {
      const detail = await appInvoke<JobDetail>("job_get", { job_id: jobId });
      setSelectedJobDetail(detail);
    } catch {
      setSelectedJobDetail(null);
    }
  };

  return (
    <JobCenter
      jobs={jobs}
      selectedJobId={selectedJobId}
      onSelect={(id) => void selectJob(id)}
      onCancel={(id) => {
        void appInvoke("job_cancel", { job_id: id }).catch(() => {});
      }}
      detail={selectedJobDetail}
    />
  );
}

function DiagnosticsDialogBody() {
  const setHelpId = useAppStore((store) => store.setHelpId);
  const setHelpOpen = useAppStore((store) => store.setHelpOpen);
  // Same dispatch as the command system's help_open: only registry topics.
  const onOpenHelp = (id: string) => {
    if (!(id in HELP_REGISTRY)) return;
    setHelpId(id as HelpId);
    setHelpOpen(true);
  };
  return <DiagnosticsCenter onOpenHelp={onOpenHelp} />;
}

/** The integration panels keep their own containers (project/hook state). */
export function HooksSettingsPanelContainer() {
  const projectState = useAppStore((store) => store.projectState);
  const prefsDraft = useAppStore((store) => store.prefsDraft);
  const setPrefsDraft = useAppStore((store) => store.setPrefsDraft);
  const setError = useAppStore((store) => store.setError);
  const { savePreferencesDraft } = useProjectStateActions();
  if (!prefsDraft) return null;
  return (
    <HooksSettingsPanel
      projectPath={projectState?.project_path ?? null}
      hooks={prefsDraft.hooks}
      onChange={(hooks) => setPrefsDraft((current) => (current ? { ...current, hooks } : current))}
      onSave={() => savePreferencesDraft()}
      onError={setError}
    />
  );
}

export function PluginsAdaptersPanelContainer() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  const dialogs = useDialogs();
  // Stable: the panel's controller re-runs its load effect when `onConfirm`
  // changes identity — an inline arrow would loop load → error → render.
  const confirmAdapterSwitch = React.useCallback(
    (message: string) =>
      dialogs.confirm({
        title: tr("Confirm adapter switch"),
        message,
        confirmText: tr("Switch"),
        cancelText: tr("Cancel"),
        defaultAction: "cancel",
      }),
    [dialogs, tr],
  );
  if (!projectState) return null;
  return (
    <PluginsAdaptersPanel
      project={projectState.project}
      onUpdateState={applyProjectState}
      onConfirm={confirmAdapterSwitch}
      onError={setError}
    />
  );
}

export function ExternalToolsPanelContainer() {
  const projectState = useAppStore((store) => store.projectState);
  const setError = useAppStore((store) => store.setError);
  const { refreshProject } = useProjectStateActions();
  // `onError` must be referentially stable: the panel's controller reloads
  // when its callbacks change identity (an inline arrow loops load → error).
  const onProjectMutated = React.useCallback(() => refreshProject(), [refreshProject]);
  return (
    <ExternalToolsPanel
      projectPath={projectState?.project_path ?? null}
      onError={setError}
      onProjectMutated={onProjectMutated}
    />
  );
}

function ExternalToolsDialogBody() {
  return <ExternalToolsPanelContainer />;
}

/** Cache dialog: the cache preferences section (stats / prune / integrity)
 * over a local OK/Cancel draft, same semantics as the Preferences dialog. */
function CacheDialogBody() {
  const tr = useTr();
  const prefsDraft = useAppStore((store) => store.prefsDraft);
  const setPrefsDraft = useAppStore((store) => store.setPrefsDraft);
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setPanobellaDialogOpen = useAppStore((store) => store.setPanobellaDialogOpen);
  const cacheStats = useAppStore((store) => store.cacheStats);
  const setCacheStats = useAppStore((store) => store.setCacheStats);
  const cacheLastCheck = useAppStore((store) => store.cacheLastCheck);
  const setCacheLastCheck = useAppStore((store) => store.setCacheLastCheck);
  const { refreshProject } = useProjectStateActions();
  const [draft, setDraft] = React.useState<PreferencesV1 | null>(prefsDraft);
  const [error, setError] = React.useState<string | null>(null);

  React.useEffect(() => {
    if (prefsDraft) setDraft(prefsDraft);
  }, [prefsDraft]);

  const update: UpdatePreferences = (updater) =>
    setDraft((current) => (current ? updater(current) : current));

  const ok = async () => {
    if (!draft) return;
    setError(null);
    try {
      setPrefsDraft(draft);
      await appInvoke("settings_set_preferences", { preferences: draft });
      const refreshed = await appInvoke<ProjectStateResponse>("project_get");
      applyProjectState(refreshed);
      await refreshProject();
      setPanobellaDialogOpen("cache", false);
    } catch (saveError) {
      setError(String(saveError));
    }
  };

  if (!draft) return null;
  return (
    <div>
      {error ? <pre className="pt-prose-error">{error}</pre> : null}
      <CachePreferencesSection
        preferences={draft}
        updatePreferences={update}
        cacheStats={cacheStats}
        setCacheStats={setCacheStats}
        cacheLastCheck={cacheLastCheck}
        setCacheLastCheck={setCacheLastCheck}
        preferenceSources={(projectState?.preferences_sources ?? {}) as PreferenceSources}
        onError={setError}
        tr={tr}
      />
      <div className="border-base-300/40 mt-4 flex justify-end gap-2 border-t pt-3">
        <PtButton onClick={() => setPanobellaDialogOpen("cache", false)}>{tr("Cancel")}</PtButton>
        <PtButton variant="primary" onClick={() => void ok()}>
          {tr("OK")}
        </PtButton>
      </div>
    </div>
  );
}

/** Fix Output Metadata dialog: the existing repair panel over the store's
 * fix path/preview (handlers moved from the retired ExportTab container). */
function FixOutputMetadataDialogBody() {
  const tr = useTr();
  const projectState = useAppStore((store) => store.projectState);
  const metadataFixPath = useAppStore((store) => store.metadataFixPath);
  const metadataFixPreview = useAppStore((store) => store.metadataFixPreview);
  const setMetadataFixPath = useAppStore((store) => store.setMetadataFixPath);
  const setMetadataFixPreview = useAppStore((store) => store.setMetadataFixPreview);
  const setError = useAppStore((store) => store.setError);
  if (!projectState) return null;
  const project = projectState.project;
  const metadata = project.metadata ?? {};

  const fixBody = (command: "metadata_fix_preview" | "metadata_fix_apply") =>
    appInvoke<MetadataFixPreviewResponse>(command, {
      path: metadataFixPath.trim(),
      lat_deg: metadata.gps?.lat_deg ?? null,
      lon_deg: metadata.gps?.lon_deg ?? null,
      alt_m: metadata.gps?.alt_m ?? null,
      heading_deg: metadata.heading_deg ?? null,
      pitch_deg: metadata.pitch_deg ?? null,
      roll_deg: metadata.roll_deg ?? null,
    });

  return (
    <MetadataFixPanel
      tr={tr}
      project={project}
      metadataFixPath={metadataFixPath}
      metadataFixPreview={metadataFixPreview}
      onPickMetadataFixPath={async () => {
        const picked = await pickOpenFile({
          title: tr("Choose existing export for metadata repair"),
          multiple: false,
          filters: [{ name: "Images", extensions: ["jpg", "jpeg", "tif", "tiff"] }],
        });
        if (picked[0]) {
          setMetadataFixPath(picked[0]);
          setMetadataFixPreview(null);
        }
      }}
      onPreviewMetadata={async () => {
        setError(null);
        try {
          setMetadataFixPreview(await fixBody("metadata_fix_preview"));
        } catch (error) {
          setError(String(error));
        }
      }}
      onApplyMetadata={async () => {
        setError(null);
        try {
          setMetadataFixPreview(await fixBody("metadata_fix_apply"));
        } catch (error) {
          setError(String(error));
        }
      }}
    />
  );
}
