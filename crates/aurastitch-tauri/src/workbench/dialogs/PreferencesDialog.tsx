import React from "react";
import {
  setCpEditorPreferences,
  useCpEditorPreferences,
  type CpEditorPreferencesV1,
} from "../../app/cpEditorPreferences";
import { useProjectStateActions } from "../../app/hooks/useProjectStateActions";
import { normalizePreferences } from "../../app/preferences";
import { CachePreferencesSection } from "../../app/preferences-panel/CachePreferencesSection";
import { ManagedPreferencesNotice } from "../../app/preferences-panel/ManagedPreferencesNotice";
import { MonitorColorPreferencesSection } from "../../app/preferences-panel/MonitorColorPreferencesSection";
import type { PreferenceSources, UpdatePreferences } from "../../app/preferences-panel/shared";
import { appInvoke } from "../../app/runtime";
import { useAppStore } from "../../app/store";
import type {
  CacheStatsResponse,
  GpuDeviceInfo,
  GpuRenderDiagnostics,
  MonitorPreviewStatusResponse,
  PreferencesV1,
  ProjectStateResponse,
} from "../../app/types";
import { k, useTr, type TranslateFn } from "../../i18n";
import { PtButton } from "../widgets/PtButton";
import { PtCheckbox } from "../widgets/PtCheckbox";
import { PtDropdown } from "../widgets/PtDropdown";
import { PtNumberField } from "../widgets/PtNumberField";
import { PtWindow, type PtWindowProps } from "../widgets/PtWindow";

/**
 * Preferences dialog: the 7-tab
 * layout — General, Default Settings, Folders & Files, Viewers, Control Point
 * Editor, Control Point Generator, Advanced. Replaces the older settings
 * modal; the GPU/monitor/cache controls and the managed-config notices
 * stay visible (invariant) inside Advanced, with the hooks/external-tools/
 * plugins panels as the quiet "AuraStitch extras" section (the extension
 * anchoring policy) until E7's Tools ▸ AuraStitch dialogs.
 *
 * Controls without an engine field render disabled with a
 * tooltip. The three
 * external-viewer slots are HIDDEN — `ExternalToolsConfigV1`'s editors are
 * handoff targets, not viewers, and no parallel settings state is added.
 */

export type PreferencesTabId =
  | "general"
  | "default_settings"
  | "folders_files"
  | "viewers"
  | "cp_editor"
  | "cp_generator"
  | "advanced";

const PREFERENCE_TABS: Array<{ id: PreferencesTabId; label: string }> = [
  // k() marks the labels for the english-locale extraction sync test: the
  // labels render through tr(tab.label) below, which the extractor cannot
  // see as a literal key.
  { id: "general", label: k("General") },
  { id: "default_settings", label: k("Default Settings") },
  { id: "folders_files", label: k("Folders & Files") },
  { id: "viewers", label: k("Viewers") },
  { id: "cp_editor", label: k("Control Point Editor") },
  { id: "cp_generator", label: k("Control Point Generator") },
  { id: "advanced", label: k("Advanced") },
];

const PREFS_FRAME = { x: 120, y: 60, width: 700, height: 520 };

function isPreferencesTabId(value: string): value is PreferencesTabId {
  return PREFERENCE_TABS.some((tab) => tab.id === value);
}

export function PreferencesDialog(props: { open: boolean; onClose: () => void }) {
  const tr = useTr();
  const prefsDraft = useAppStore((store) => store.prefsDraft);
  const setPrefsDraft = useAppStore((store) => store.setPrefsDraft);
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const cacheStats = useAppStore((store) => store.cacheStats);
  const setCacheStats = useAppStore((store) => store.setCacheStats);
  const cacheLastCheck = useAppStore((store) => store.cacheLastCheck);
  const setCacheLastCheck = useAppStore((store) => store.setCacheLastCheck);
  const monitorPreviewStatus = useAppStore((store) => store.monitorPreviewStatus);
  const sessionRestoreEnabled = useAppStore((store) => store.sessionRestoreEnabled);
  const gpuDevices = useAppStore((store) => store.gpuDevices);
  const gpuDevicesError = useAppStore((store) => store.gpuDevicesError);
  const gpuDevicesLoaded = useAppStore((store) => store.gpuDevicesLoaded);
  const {
    refreshProject,
    refreshMonitorPreviewStatus,
    savePreferencesDraft: _savePreferencesDraft,
  } = useProjectStateActions();
  const cpEditorPrefs = useCpEditorPreferences();

  // Local draft (OK/Cancel semantics); OK writes it into the store
  // draft and persists through settings_set_preferences (the save action
  // also applies the runtime effects — cache dir swap, pipeline settings).
  const [draft, setDraft] = React.useState<PreferencesV1 | null>(prefsDraft);
  const [activeTab, setActiveTab] = React.useState<PreferencesTabId>("general");
  const [error, setError] = React.useState<string | null>(null);

  // Create panel's "Settings..." link focuses the Advanced tab.
  React.useEffect(() => {
    const openTab = (event: Event) => {
      const detail = (event as CustomEvent<string>).detail;
      if (isPreferencesTabId(detail)) setActiveTab(detail);
    };
    window.addEventListener("aurastitch:preferences-tab", openTab);
    return () => window.removeEventListener("aurastitch:preferences-tab", openTab);
  }, []);

  const draftSeeded = React.useRef(false);
  React.useEffect(() => {
    if (!props.open) draftSeeded.current = false;
    else if (!draftSeeded.current && prefsDraft) {
      setDraft(prefsDraft);
      draftSeeded.current = true;
    }
  }, [props.open, prefsDraft]);

  const update: UpdatePreferences = (updater) =>
    setDraft((current) => (current ? updater(current) : current));

  // Language and theme apply live while the dialog is open (the "(applies
  // immediately)" rows) — Cancel must not keep an applied change: remember
  // the pre-change store values at the first live change and restore them.
  const liveAppliedRef = React.useRef<{
    language: string;
    theme: PreferencesV1["theme"];
  } | null>(null);
  React.useEffect(() => {
    if (props.open) liveAppliedRef.current = null;
  }, [props.open]);

  const cancel = () => {
    const applied = liveAppliedRef.current;
    if (applied) {
      setPrefsDraft((current) =>
        current ? normalizePreferences({ ...current, ...applied }) : current,
      );
    }
    props.onClose();
  };

  const ok = async () => {
    if (!draft) return;
    setError(null);
    try {
      // OK/Cancel: persist THIS dialog's draft. `savePreferencesDraft`
      // reads the store draft (a render behind this dialog's edits), so the
      // save flow is inlined here with the local draft — the store draft is
      // still updated first so the rest of the app sees the new values.
      setPrefsDraft(draft);
      const refreshed = await appInvoke<ProjectStateResponse>("settings_set_restore_last_session", {
        enabled: sessionRestoreEnabled,
      });
      applyProjectState(refreshed);
      await appInvoke("settings_set_preferences", { preferences: draft });
      await refreshProject();
      await refreshMonitorPreviewStatus();
      props.onClose();
    } catch (saveError) {
      setError(String(saveError));
    }
  };

  if (!props.open) return null;

  const frame: PtWindowProps["frame"] = { ...PREFS_FRAME, z: 70, open: true };

  return (
    <PtWindow
      id="preferences"
      title={tr("Preferences")}
      frame={frame}
      topZ={70}
      onFocus={() => {}}
      onClose={cancel}
      onMove={() => {}}
      onResize={() => {}}
    >
      {!draft ? (
        <div className="pt-prefs-loading">{tr("(loading…)")}</div>
      ) : (
        <div className="pt-prefs" data-testid="preferences-dialog">
          <div className="pt-prefs-tabs" role="tablist" aria-label={tr("Preferences")}>
            {PREFERENCE_TABS.map((tab) => (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={activeTab === tab.id}
                className={
                  activeTab === tab.id ? "pt-prefs-tab pt-prefs-tab-active" : "pt-prefs-tab"
                }
                onClick={() => setActiveTab(tab.id)}
                data-testid={`prefs-tab-${tab.id}`}
              >
                {tr(tab.label)}
              </button>
            ))}
          </div>

          <div className="pt-prefs-content" data-testid={`prefs-content-${activeTab}`}>
            {activeTab === "general" ? (
              <GeneralTab
                draft={draft}
                update={update}
                onLiveChange={(patch) => {
                  // Language/theme apply immediately (AppShell reads the
                  // store draft for the i18n locale + theme), while the
                  // dialog draft keeps Cancel semantics for everything else.
                  // Cancel reverts exactly these live-applied surfaces.
                  if (liveAppliedRef.current === null) {
                    liveAppliedRef.current = {
                      language: prefsDraft?.language ?? "en",
                      theme: prefsDraft?.theme ?? null,
                    };
                  }
                  update((current) => ({ ...current, ...patch }));
                  setPrefsDraft((current) =>
                    current ? normalizePreferences({ ...current, ...patch }) : current,
                  );
                }}
              />
            ) : null}
            {activeTab === "default_settings" ? (
              <div className="pt-prefs-help">
                <p>
                  {tr(
                    "Default settings for new projects come from the managed defaults deployed to this machine (global config dir), or from a template applied through File ▸ Apply Template.",
                  )}
                </p>
                <p>{tr("There is currently no “make these settings the default” action.")}</p>
              </div>
            ) : null}
            {activeTab === "folders_files" ? (
              <FoldersFilesTab draft={draft} update={update} />
            ) : null}
            {activeTab === "viewers" ? (
              <div className="pt-prefs-help">
                <p>
                  {tr(
                    "Panorama outputs open with the operating system's default application for their file type (the “View...” button in the Create Panorama panel).",
                  )}
                </p>
                <p>
                  {tr(
                    "External editor handoff targets are managed under Tools ▸ AuraStitch ▸ External Tools — they are round-trip editors, not viewers.",
                  )}
                </p>
              </div>
            ) : null}
            {activeTab === "cp_editor" ? (
              <CpEditorTab prefs={cpEditorPrefs} onChange={setCpEditorPreferences} />
            ) : null}
            {activeTab === "cp_generator" ? <CpGeneratorTab /> : null}
            {activeTab === "advanced" ? (
              <AdvancedTab
                draft={draft}
                update={update}
                gpuDevices={gpuDevices}
                gpuDevicesError={gpuDevicesError}
                gpuDevicesLoaded={gpuDevicesLoaded}
                cacheStats={cacheStats}
                setCacheStats={setCacheStats}
                cacheLastCheck={cacheLastCheck}
                setCacheLastCheck={setCacheLastCheck}
                preferenceSources={(projectState?.preferences_sources ?? {}) as PreferenceSources}
                anyManagedPreference={Object.values(projectState?.preferences_sources ?? {}).some(
                  (value) => value === "managed",
                )}
                managedDefaultsPath={projectState?.managed_defaults_path ?? null}
                managedDefaultsWarnings={projectState?.managed_defaults_warnings ?? []}
                monitorPreviewStatus={monitorPreviewStatus}
                onError={setError}
              />
            ) : null}
          </div>

          {error ? <div className="pt-prefs-error">{error}</div> : null}
          <div className="pt-prefs-buttons">
            <PtButton variant="default" onClick={() => void ok()}>
              {tr("OK")}
            </PtButton>
            <PtButton onClick={cancel}>{tr("Cancel")}</PtButton>
          </div>
        </div>
      )}
    </PtWindow>
  );
}

/** Self-updater controls: the opt-in gate plus an explicit
 * "check now" affordance. The command refuses to run while the gate is off. */
function UpdaterPrefsRow(props: { draft: PreferencesV1; update: UpdatePreferences }) {
  const tr = useTr();
  const [updateStatus, setUpdateStatus] = React.useState<string | null>(null);
  const [checking, setChecking] = React.useState(false);
  const autoCheck = props.draft.updates.auto_check;
  const checkNow = async () => {
    setChecking(true);
    try {
      setUpdateStatus(await appInvoke<string>("updates_check_now"));
    } catch (error) {
      setUpdateStatus(String(error));
    } finally {
      setChecking(false);
    }
  };
  return (
    <>
      <PtCheckbox
        label={tr("Automatically check for software updates")}
        checked={autoCheck}
        onChange={(checked) => {
          props.update((current) => ({ ...current, updates: { auto_check: checked } }));
          setUpdateStatus(null);
        }}
        title={tr(
          "Off by default — nothing contacts the update server unless you enable this and use “Check now”.",
        )}
      />
      <div className="pt-prefs-row">
        <PtButton disabled={!autoCheck || checking} onClick={() => void checkNow()}>
          {checking ? tr("Checking…") : tr("Check for updates now")}
        </PtButton>
        {updateStatus ? <span className="pt-prefs-note">{updateStatus}</span> : null}
      </div>
    </>
  );
}

function GeneralTab(props: {
  draft: PreferencesV1;
  update: UpdatePreferences;
  onLiveChange: (patch: Partial<PreferencesV1>) => void;
}) {
  const tr = useTr();
  const unbacked = tr("Not available in this build.");
  return (
    <div className="pt-prefs-general">
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Language:")}</span>
        <PtDropdown
          ariaLabel="Language"
          value={props.draft.language}
          options={[
            { value: "en", label: tr("English") },
            { value: "es", label: tr("Spanish") },
            { value: "fr", label: tr("French") },
          ]}
          onChange={(value) => props.onLiveChange({ language: value })}
        />
        <span className="pt-prefs-note">{tr("(applies immediately)")}</span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Theme:")}</span>
        <PtDropdown
          value={props.draft.theme ?? "dark"}
          options={[
            { value: "dark", label: tr("Dark") },
            { value: "light", label: tr("Light") },
            { value: "system", label: tr("System") },
          ]}
          onChange={(value) =>
            props.onLiveChange({
              theme: value === "dark" || value === "light" || value === "system" ? value : null,
            })
          }
          title={tr("The theme applies live; dark is the default.")}
        />
        <span className="pt-prefs-note">{tr("(applies immediately)")}</span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Font & icon size:")}</span>
        <input
          className="pt-input pt-prefs-narrow"
          value="100 %"
          readOnly
          disabled
          title={unbacked}
        />
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Show tooltips:")}</span>
        <PtDropdown
          value="yes"
          disabled
          title={unbacked}
          options={[{ value: "yes", label: tr("Yes") }]}
          onChange={() => {}}
        />
      </div>
      <UpdaterPrefsRow draft={props.draft} update={props.update} />
      <div className="pt-prefs-row">
        <span data-testid="reset-warnings">
          <PtButton
            onClick={() =>
              props.update((current) => ({ ...current, warning_acknowledgements: {} }))
            }
            title={tr("Brings back every question you chose to skip.")}
          >
            {tr("Reset all warning messages")}
          </PtButton>
        </span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">
          {tr("After sending projects to the Batch Stitcher:")}
        </span>
        <PtDropdown
          value={props.draft.close_batch_stitcher_when_done === true ? "close" : "leave_open"}
          options={[
            { value: "leave_open", label: tr("Leave the Batch Stitcher open") },
            { value: "close", label: tr("Switch back to the main window") },
          ]}
          onChange={(value) =>
            props.update((current) => ({
              ...current,
              close_batch_stitcher_when_done: value === "close",
            }))
          }
          title={tr(
            "What happens in the main window after a project is queued in the Batch Stitcher.",
          )}
        />
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Mouse wheel:")}</span>
        <PtDropdown
          value="scroll"
          disabled
          title={unbacked}
          options={[{ value: "scroll", label: tr("Scrolling (hold down Cmd for zooming)") }]}
          onChange={() => {}}
        />
      </div>
      <PtCheckbox
        label={tr("Keep multiple panels open in the side bar in the Panorama Editor")}
        checked={false}
        disabled
        onChange={() => {}}
        title={tr(
          "The Panorama Editor currently shows one section at a time, so this option is not available yet.",
        )}
      />
    </div>
  );
}

function FoldersFilesTab(props: { draft: PreferencesV1; update: UpdatePreferences }) {
  const tr = useTr();
  const unbacked = tr("Not available in this build.");
  const dirRow = (
    label: string,
    key: "cache_dir" | "scratch_dir",
    tooltip: string,
    placeholder: string,
  ) => (
    <div className="pt-prefs-row" key={key}>
      <span className="pt-prefs-label">{label}</span>
      <input
        className="pt-input pt-prefs-wide"
        value={props.draft[key] ?? ""}
        placeholder={tr(placeholder)}
        aria-label={label}
        onChange={(event) =>
          props.update((current) => ({
            ...current,
            [key]: event.target.value.trim() || null,
          }))
        }
      />
      <PtButton disabled title={unbacked}>
        {tr("Browse...")}
      </PtButton>
      <PtButton
        onClick={() => props.update((current) => ({ ...current, [key]: null }))}
        disabled={props.draft[key] == null}
        title={tr("Resets this folder to its default location.")}
      >
        {tr("Reset")}
      </PtButton>
      <span className="pt-prefs-note" title={tooltip}>
        ⓘ
      </span>
    </div>
  );
  return (
    <div className="pt-prefs-folders">
      <div className="pt-section-header">
        <h2>{tr("Temporary files")}</h2>
      </div>
      <p className="pt-prefs-note-text">
        {tr(
          "AuraStitch uses two temporary-file locations: the tile cache for previews and renders, and the scratch space for large final renders.",
        )}
      </p>
      {dirRow(
        tr("Cache folder:"),
        "cache_dir",
        tr("Tile cache for previews and renders."),
        "(default app cache dir)",
      )}
      {dirRow(
        tr("Scratch folder:"),
        "scratch_dir",
        tr("Scratch space for out-of-core final renders (large temporary tile files)."),
        "(default app scratch dir)",
      )}
      <div className="pt-section-header">
        <h2>{tr("Default folders")}</h2>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Default folder for templates:")}</span>
        <input className="pt-input pt-prefs-wide" value="" readOnly disabled title={unbacked} />
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Default folder for Batch Lists:")}</span>
        <input className="pt-input pt-prefs-wide" value="" readOnly disabled title={unbacked} />
      </div>
    </div>
  );
}

function CpEditorTab(props: {
  prefs: CpEditorPreferencesV1;
  onChange: (patch: Partial<CpEditorPreferencesV1>) => void;
}) {
  const tr = useTr();
  const unbacked = tr("Not available in this build.");
  return (
    <div className="pt-prefs-cpeditor">
      <div className="pt-section-header">
        <h2>{tr("Magnifier")}</h2>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Size:")}</span>
        <PtNumberField
          value={props.prefs.loupe_size_px}
          min={5}
          max={201}
          step={2}
          onCommit={(value) => props.onChange({ loupe_size_px: Math.round(value) })}
          title={tr("Magnifier loupe box size in source-image pixels.")}
        />
        <span>x</span>
        <span className="pt-prefs-label">{tr("source image pixels")}</span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Magnification")}</span>
        <PtNumberField
          value={props.prefs.loupe_magnification}
          min={1}
          max={12}
          step={1}
          onCommit={(value) => props.onChange({ loupe_magnification: Math.round(value) })}
          title={tr("Magnifier zoom factor.")}
        />
        <span>x</span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Auto Contrast:")}</span>
        <PtCheckbox
          label={tr("Normalize contrast in the zoom panes and magnifier (display only)")}
          checked={props.prefs.auto_contrast}
          onChange={(checked) => props.onChange({ auto_contrast: checked })}
        />
      </div>
      <div className="pt-section-header">
        <h2>{tr("Editor behavior")}</h2>
      </div>
      <PtCheckbox
        label={tr("Auto jump to the next pair after adding a control point")}
        checked={props.prefs.auto_jump}
        onChange={(checked) => props.onChange({ auto_jump: checked })}
      />
      <PtCheckbox
        label={tr("Link scrollbars of the two zoom panes")}
        checked={props.prefs.link_scrollbars}
        onChange={(checked) => props.onChange({ link_scrollbars: checked })}
      />
      <PtCheckbox
        label={tr("Auto add the matching point after the first click")}
        checked={props.prefs.auto_add}
        onChange={(checked) => props.onChange({ auto_add: checked })}
      />
      <PtCheckbox
        label={tr("Show control point labels in magnifier")}
        checked={false}
        disabled
        onChange={() => {}}
        title={unbacked}
      />
      <PtCheckbox
        label={tr("Only show magnifier when mouse pointer is in image")}
        checked={false}
        disabled
        onChange={() => {}}
        title={unbacked}
      />
      <PtCheckbox
        label={tr("Reset ‘CP type to add’ when switching to different images")}
        checked={false}
        disabled
        onChange={() => {}}
        title={unbacked}
      />
    </div>
  );
}

function CpGeneratorTab() {
  const tr = useTr();
  const unbacked = tr("Not available in this build.");
  // The assistant's limits live on the project (persisted with it), not in
  // the app preferences — this tab edits the live project's assistant caps.
  const projectState = useAppStore((store) => store.projectState);
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  const setError = useAppStore((store) => store.setError);
  // 200 overlapping pairs. Only a display fallback for
  // projects without assistant settings — the live value comes from the
  // project (schema default applies for fresh projects).
  const cap = projectState?.project.control_point_assistant?.missing_pairs_cap ?? 200;

  const persistCap = async (value: number) => {
    try {
      const next = await appInvoke<ProjectStateResponse>("project_set_control_point_assistant", {
        missing_pairs_cap: Math.max(1, Math.round(value)),
      });
      applyProjectState(next);
    } catch (error) {
      setError(String(error));
    }
  };

  return (
    <div className="pt-prefs-cpgen">
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Generate at most")}</span>
        <input className="pt-input pt-prefs-narrow" value="25" readOnly disabled title={unbacked} />
        <span className="pt-prefs-label">{tr("control points per image pair")}</span>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Analyze at most")}</span>
        <PtNumberField
          value={cap}
          min={1}
          max={10000}
          step={1}
          onCommit={(value) => void persistCap(value)}
          title={tr(
            "How many missing image pairs the control point assistant analyzes per run (missing_pairs_cap, stored with the project).",
          )}
        />
        <span className="pt-prefs-label">
          {tr("missing image pairs when generating control points")}
        </span>
      </div>
      <p className="pt-prefs-note-text">
        {tr(
          "The number of control points per pair is managed automatically; the adjustable limit is how many missing image pairs the assistant analyzes per run.",
        )}
      </p>
    </div>
  );
}

/**
 * Known GPU fallback reasons mapped to user-facing phrasing. The needles are
 * the engine's stable configuration-choice strings (final_render_quality/gpu_setup.rs);
 * error/detail strings ("… failed: …") and anything unknown fall through
 * verbatim — those are diagnostics, not settings advice.
 */
function friendlyGpuFallbackReason(reason: string, tr: TranslateFn): string {
  if (reason.includes("hole_fill mode is off"))
    return tr("Hole-fill mode is off — enable it to use the GPU for this stage.");
  if (reason.includes("dither mode is not OrderedBayer8"))
    return tr("GPU dithering requires the “Ordered (Bayer 8x8)” dither setting.");
  if (reason.includes("tonemap params are not set"))
    return tr("No tone mapper is active — this stage has nothing to do.");
  if (reason.includes("effective blend mode is feather"))
    return tr("Feather blending (zero-overlap) always runs on the CPU.");
  if (reason.includes("projection is not spherical"))
    return tr("GPU warp sampling requires a spherical projection.");
  if (reason.includes("editor view/crop active"))
    return tr("GPU warp sampling is unavailable while a view or crop is active.");
  if (reason.includes("localwarp enabled"))
    return tr("GPU warp sampling is unavailable while a local warp mesh is active.");
  if (reason.includes("camera translation present"))
    return tr("GPU warp sampling is unavailable for camera solves with translations.");
  if (reason.includes("inputs need >8-bit precision"))
    return tr("GPU warp sampling requires 8-bit-per-channel inputs.");
  if (reason.includes("FloydSteinberg dither stays CPU"))
    return tr("Floyd–Steinberg dithering is inherently sequential and stays on the CPU.");
  if (reason.includes("view transform is not None"))
    return tr("A color view transform is active — the fused GPU encode is unavailable.");
  if (reason.includes("output primaries are not BT.709"))
    return tr("The fused GPU encode requires BT.709 output.");
  if (reason.includes("gpu feature not enabled in this build"))
    return tr("GPU acceleration is not compiled into this build.");
  if (reason === "gpu fused encode unsupported")
    return tr("This output combination renders the encode stage on the CPU.");
  return reason;
}

/**
 * Diagnostics readout for the Hardware acceleration section: which render
 * path the last completed desktop render used (GPU device / CPU), with the
 * renderer's own fallback reason when the GPU was requested but could not
 * run, plus one compact per-stage row for every non-warp stage the render's
 * run report recorded (ADR-0029 stage telemetry + the ADR-0031 fused slot).
 * Sourced from the backend's run-report telemetry
 * (`settings_get_gpu_render_diagnostics`), fetched fresh when the Advanced
 * tab mounts.
 */
function GpuDiagnosticsReadout() {
  const tr = useTr();
  const [diag, setDiag] = React.useState<GpuRenderDiagnostics | null | "loading">("loading");
  React.useEffect(() => {
    let alive = true;
    appInvoke<GpuRenderDiagnostics | null>("settings_get_gpu_render_diagnostics")
      .then((value) => {
        if (alive) setDiag(value);
      })
      .catch(() => {
        if (alive) setDiag(null);
      });
    return () => {
      alive = false;
    };
  }, []);
  if (diag === "loading" || diag === null) return null;
  let line: string;
  if (diag.used) {
    const device = diag.selected_device_name ?? diag.selected_device_id ?? "";
    const backend = diag.selected_backend ?? "";
    line =
      backend && device
        ? tr("Last render: GPU ({backend}) — {device}", { backend, device })
        : backend
          ? tr("Last render: GPU ({backend})", { backend })
          : tr("Last render: GPU");
  } else if (diag.requested && diag.fallback_reason) {
    line = tr("Last render: CPU — GPU fallback ({reason})", {
      reason: friendlyGpuFallbackReason(diag.fallback_reason, tr),
    });
  } else {
    line = tr("Last render: CPU");
  }
  // Per-stage chips (ADR-0029 telemetry + ADR-0031 fused slot): one compact
  // row per recorded non-warp stage, with the stage's own fallback reason
  // (shown user-friendly; the raw engine string stays in the tooltip).
  // Absent entirely when the report recorded no stages (GPU off, or a report
  // that predates the fields) — empty chips would read as a false signal.
  const stageChips =
    diag.stages.length > 0 ? (
      <ul className="pt-gpu-stages" data-testid="gpu-stage-list">
        {diag.stages.map((stage) => {
          // "this stage has nothing to do" is informational,
          // not a misconfiguration — render it muted instead of alarming red.
          const idle = !stage.used && stage.fallback_reason?.includes("tonemap params are not set");
          const chipClass = stage.used
            ? "pt-gpu-stage"
            : idle
              ? "pt-gpu-stage pt-gpu-stage-idle"
              : "pt-gpu-stage pt-gpu-stage-fallback";
          return (
            <li
              key={stage.stage}
              className={chipClass}
              data-testid={`gpu-stage-${stage.stage}`}
              title={stage.fallback_reason ?? undefined}
            >
              {stage.used
                ? tr("Stage {stage}: GPU", { stage: stage.stage })
                : stage.fallback_reason
                  ? tr("Stage {stage}: CPU — fallback ({reason})", {
                      stage: stage.stage,
                      reason: friendlyGpuFallbackReason(stage.fallback_reason, tr),
                    })
                  : tr("Stage {stage}: CPU", { stage: stage.stage })}
            </li>
          );
        })}
      </ul>
    ) : null;
  return (
    <>
      <p
        className="pt-prefs-note-text"
        data-testid="gpu-render-diagnostics"
        title={diag.requested && diag.fallback_reason ? diag.fallback_reason : undefined}
      >
        {line}
      </p>
      {stageChips}
    </>
  );
}

function AdvancedTab(props: {
  draft: PreferencesV1;
  update: UpdatePreferences;
  gpuDevices: GpuDeviceInfo[];
  gpuDevicesError: string | null;
  gpuDevicesLoaded: boolean;
  cacheStats: CacheStatsResponse | null;
  setCacheStats: (value: CacheStatsResponse | null) => void;
  cacheLastCheck: { corrupt: number; missing_meta: number } | null;
  setCacheLastCheck: (value: { corrupt: number; missing_meta: number } | null) => void;
  preferenceSources: PreferenceSources;
  anyManagedPreference: boolean;
  managedDefaultsPath: string | null;
  managedDefaultsWarnings: string[];
  monitorPreviewStatus: MonitorPreviewStatusResponse | null;
  onError: (message: string | null) => void;
}) {
  const tr = useTr();
  const unbacked = tr("Not available in this build.");
  const currentMonitorKey = props.monitorPreviewStatus?.current_monitor?.key ?? null;
  const currentMonitorOverridePath =
    currentMonitorKey != null
      ? (props.draft.monitor_color_preview.per_monitor_profiles[currentMonitorKey] ?? "")
      : "";
  return (
    <div className="pt-prefs-advanced">
      <ManagedPreferencesNotice
        anyManagedPreference={props.anyManagedPreference}
        managedDefaultsPath={props.managedDefaultsPath}
        managedDefaultsWarnings={props.managedDefaultsWarnings}
        tr={tr}
      />
      <div className="pt-section-header">
        <h2>{tr("Hardware acceleration")}</h2>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("GPU acceleration:")}</span>
        <PtDropdown
          ariaLabel="GPU acceleration"
          value={props.draft.gpu_default}
          options={[
            { value: "if_available", label: tr("Automatic") },
            { value: "on", label: tr("On") },
            { value: "off", label: tr("Off") },
            { value: "specific", label: tr("Specific device") },
          ]}
          onChange={(value) =>
            props.update((current) => ({
              ...current,
              gpu_default: value as PreferencesV1["gpu_default"],
            }))
          }
          title={tr(
            "Automatic (default) prefers the GPU with an automatic CPU fallback; Off forces the CPU reference path.",
          )}
        />
      </div>
      {props.draft.gpu_default === "specific" ? (
        <div className="pt-prefs-row">
          <span className="pt-prefs-label">{tr("GPU device:")}</span>
          <PtDropdown
            ariaLabel="GPU device"
            value={props.draft.gpu_device_id ?? ""}
            options={
              props.gpuDevices.length > 0
                ? props.gpuDevices.map((device) => ({
                    value: device.id,
                    label: `${device.name} (${device.device_type}, ${device.backend})`,
                  }))
                : [{ value: "", label: tr("(no devices found)") }]
            }
            onChange={(value) =>
              props.update((current) => ({ ...current, gpu_device_id: value || null }))
            }
            title={
              props.gpuDevices.length > 0
                ? tr("Adapter name with its device type and graphics backend.")
                : undefined
            }
          />
        </div>
      ) : null}
      {props.gpuDevicesLoaded && props.gpuDevices.length === 0 && !props.gpuDevicesError ? (
        <p className="pt-prefs-note-text">
          {tr("No GPU adapters were found — renders use the CPU path (the automatic fallback).")}
        </p>
      ) : null}
      {props.gpuDevicesError ? <div className="pt-prefs-error">{props.gpuDevicesError}</div> : null}
      <GpuDiagnosticsReadout />
      <PtCheckbox
        label={tr("Use GPU acceleration for Panorama Editor and Detail Viewer")}
        checked
        disabled
        onChange={() => {}}
        title={tr(
          "Always on — the Panorama Editor falls back to engine frames automatically when hardware rendering is unavailable.",
        )}
      />
      <div className="pt-section-header">
        <h2>{tr("Memory & compute")}</h2>
      </div>
      <div className="pt-prefs-row">
        <span className="pt-prefs-label">{tr("Use at most")}</span>
        <input className="pt-input pt-prefs-narrow" value="" readOnly disabled title={unbacked} />
        <span className="pt-prefs-label">{tr("MB of RAM memory")}</span>
        <PtCheckbox label={tr("Automatic")} checked disabled onChange={() => {}} title={unbacked} />
      </div>
      <PtButton disabled title={unbacked}>
        {tr("Proxy...")}
      </PtButton>

      <div className="pt-section-header">
        <h2>{tr("Monitor preview")}</h2>
      </div>
      <MonitorColorPreferencesSection
        preferences={props.draft}
        updatePreferences={props.update}
        monitorPreviewStatus={props.monitorPreviewStatus}
        currentMonitorKey={currentMonitorKey}
        currentMonitorOverridePath={currentMonitorOverridePath}
        preferenceSources={props.preferenceSources}
        tr={tr}
      />

      <div className="pt-section-header">
        <h2>{tr("Cache")}</h2>
      </div>
      <CachePreferencesSection
        preferences={props.draft}
        updatePreferences={props.update}
        cacheStats={props.cacheStats}
        setCacheStats={props.setCacheStats}
        cacheLastCheck={props.cacheLastCheck}
        setCacheLastCheck={props.setCacheLastCheck}
        preferenceSources={props.preferenceSources}
        onError={props.onError}
        tr={tr}
      />

      {/* The hooks/external-tools/plugins panels live in their Tools ▸
          AuraStitch dialogs; the interim "extras" section here is
          retired with it. */}
    </div>
  );
}
