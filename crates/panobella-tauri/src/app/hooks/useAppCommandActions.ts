import React from "react";
import type { CommandActions } from "../../commands/types";
import { HELP_REGISTRY, helpIdForTab, type HelpId } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import { DEFAULT_WORKSPACE_LAYOUT, type WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { NEW_PROJECT_NAME, PROJECT_FILTER } from "../../lib/paths";
import { pickOpenFolder, pickSaveFile, openFilesOrType, saveFileOrType } from "../../tauriDialogs";
import type { UiMode, UiModeTabId } from "../../uiMode";
import { normalizeUiTabId } from "../../uiMode";
import { closePtWindow, openPtWindow, togglePtWindow } from "../../workbench/shell/windowsSlice";
import type { AddPhotosPolicy } from "../addPhotosPolicy";
import { getCpEditorPreferences, setCpEditorPreferences } from "../cpEditorPreferences";
import { appInvoke, appIsMacLikePlatform } from "../runtime";
import { useAppStoreApi, type AppStoreActions } from "../store";
import type {
  AppendProjectResponse,
  BatchListDetailResponse,
  JobDetail,
  JobSummary,
  ProjectStateResponse,
} from "../types";
import { stepHistory } from "../undoGroups";
import { isSimpleModePanel } from "./useUiModeGate";

/** The stale-solution gate promise (AppShell owns the alert UI). */
export type StaleGate = (purpose: "preview" | "create") => Promise<boolean>;

type RequestFieldOptions = {
  title: string;
  label: string;
  description?: string | null;
  initialValue?: string;
  placeholder?: string;
  confirmText?: string;
  validate?: (value: string) => string | null;
};

type UseAppCommandActionsArgs = {
  tr: (key: string, vars?: I18nVars) => string;
  confirmDiscardDirty: () => Promise<boolean>;
  requestPathField: (opts: RequestFieldOptions) => Promise<string | null>;
  requestSingleField: (
    opts: RequestFieldOptions & { type?: "text" | "number" },
  ) => Promise<string | null>;
  requestTextBlock: (opts: RequestFieldOptions) => Promise<string | null>;
  confirmDialog: (opts: {
    title: string;
    message: string;
    confirmText?: string;
    cancelText?: string;
    defaultAction?: "confirm" | "cancel";
  }) => Promise<boolean>;
  stateRef: React.MutableRefObject<ProjectStateResponse | null>;
  tabRef: React.MutableRefObject<string>;
  dualFisheyeRef: React.MutableRefObject<boolean>;
  fisheyeModelRef: React.MutableRefObject<string>;
  editorDetailApiRef: React.MutableRefObject<null | {
    isActive: () => boolean;
    visibleSourceCount: () => number;
    getZoom?: () => number | null;
    prevSource: () => Promise<void>;
    nextSource: () => Promise<void>;
    setZoom: (zoom: number) => Promise<void>;
  }>;
  latestOutputRef: React.MutableRefObject<string | null>;
  exportLegacyQtvr: boolean;
  exportFormat: "png" | "png16" | "jpeg" | "tiff" | "exr" | "jxl" | "jxl16" | "jp2" | "psd" | "psb";
  exportIndividualLayers: boolean;
  exportFormatOptions: {
    jpegQuality: number;
    /** JPEG chroma subsampling (4:4:4 = full colour). */
    jpegChroma: "444" | "422" | "420";
    tiffBitDepth: 8 | 16;
    tiffCompression: "none" | "lzw" | "zip";
    /** 8-bit output dithering; "default" omits the format_options field. */
    dither: "default" | "none" | "ordered" | "floyd-steinberg";
  };
  setSourceImagesView: (view: "list" | "thumbnails") => void;
  applyProjectState: (state: ProjectStateResponse) => void;
  setError: (message: string | null) => void;
  setSelectedImageIds: (value: Set<number>) => void;
  /** Latest source-image selection (Images-menu commands act on it). */
  selectedImageIdsRef: React.MutableRefObject<Set<number>>;
  setLensDatabaseOpen: (value: boolean) => void;
  setCameraDatabaseOpen: (value: boolean) => void;
  setRecipesOpen: (value: boolean) => void;
  setPanobellaDialogOpen: (
    id:
      | "job_history"
      | "diagnostics"
      | "external_tools"
      | "hooks"
      | "plugins_adapters"
      | "cache"
      | "fix_output_metadata",
    open: boolean,
  ) => void;
  /** Upserts a job summary (progress dialog seeds from the store). */
  upsertJob: (job: JobSummary) => void;
  resetTransientUi: () => void;
  /** Value of the header "save as" path field; honored by project_save. */
  saveAsPath: string;
  setBatchListDetails: (value: BatchListDetailResponse[]) => void;
  setTab: (tab: UiModeTabId) => void;
  setLayout: AppStoreActions["setLayout"];
  setPaletteOpen: (value: boolean) => void;
  setShortcutsOpen: (value: boolean) => void;
  setHelpId: (value: HelpId | null) => void;
  setHelpOpen: (value: boolean) => void;
  setPreferencesOpen: (value: boolean) => void;
  setRecentOpen: (value: boolean) => void;
  setRecoveryOpen: (value: boolean) => void;
  setAboutOpen: (value: boolean) => void;
  /** The ui-mode gate (AppShell owns the PtAlert); resolves to
   * the applied mode or null when the switch was cancelled. */
  uiModeGateRef: React.MutableRefObject<(mode: UiMode) => Promise<UiMode | null>>;
  /** The stale-solution gate (AppShell owns the PtAlert). */
  staleGateRef: React.MutableRefObject<StaleGate>;
  addPolicyRef: React.RefObject<AddPhotosPolicy>;
};

const DETAIL_ZOOM_STEPS = [1, 2, 4, 8];

/**
 * Image picker filter for source-image imports: exactly the input extensions
 * the engine decodes (panobella-core `input.rs` standard/JXL/JPEG-2000/insp
 * routing, macOS HEIF, and `raw.rs` RAW_EXTENSIONS). Deliberately absent: webp/bmp/gif/
 * avif — the compiled `image` crate features do not include them, so such a
 * pick would only fail decode validation later.
 */
const IMAGE_PICKER_FILTER = {
  name: "Images",
  extensions: [
    "jpg",
    "jpeg",
    "jpe",
    "png",
    "tif",
    "tiff",
    "hdr",
    "exr",
    "pbm",
    "pgm",
    "ppm",
    "pnm",
    "jxl",
    "jp2",
    "j2k",
    "j2c",
    "jpc",
    "jpx",
    "insp",
    "3fr",
    "ari",
    "arw",
    "bay",
    "cap",
    "cr2",
    "cr3",
    "crw",
    "dcr",
    "dng",
    "erf",
    "fff",
    "iiq",
    "k25",
    "kdc",
    "mdc",
    "mef",
    "mos",
    "mrw",
    "nef",
    "nrw",
    "orf",
    "pef",
    "ptx",
    "pxn",
    "raf",
    "raw",
    "rdc",
    "rw2",
    "rwl",
    "sr2",
    "srf",
    "srw",
    "x3f",
  ],
};

export function useAppCommandActions({
  tr,
  confirmDiscardDirty,
  requestPathField,
  requestSingleField,
  requestTextBlock,
  confirmDialog,
  stateRef,
  tabRef,
  dualFisheyeRef,
  fisheyeModelRef,
  editorDetailApiRef,
  latestOutputRef,
  exportLegacyQtvr,
  exportFormat,
  exportIndividualLayers,
  exportFormatOptions,
  setSourceImagesView,
  applyProjectState,
  setError,
  resetTransientUi,
  saveAsPath,
  setSelectedImageIds,
  selectedImageIdsRef,
  setLensDatabaseOpen,
  setCameraDatabaseOpen,
  setRecipesOpen,
  setPanobellaDialogOpen,
  upsertJob,
  setBatchListDetails,
  setTab,
  setLayout,
  setPaletteOpen,
  setShortcutsOpen,
  setHelpId,
  setHelpOpen,
  setPreferencesOpen,
  setRecentOpen,
  setRecoveryOpen,
  setAboutOpen,
  uiModeGateRef,
  staleGateRef,
  addPolicyRef,
}: UseAppCommandActionsArgs): CommandActions {
  // Raw handle for call-time reads/writes inside event handlers (see
  // useAppStoreApi): the Batch Builder wizard's open flag lives in the store
  // because the floating window renders from MainShell's store subscriptions.
  const appStoreApi = useAppStoreApi();
  return React.useMemo(() => {
    function openHelpId(id: string) {
      if (!(id in HELP_REGISTRY)) return;
      setHelpId(id as HelpId);
      setHelpOpen(true);
    }

    function openHelpForTab(tab: string) {
      const normalized = normalizeUiTabId(tab);
      // The Picture window has one page of its own.
      openHelpId(document.querySelector(".pw-root") ? "window.picture" : helpIdForTab(normalized));
    }

    function updateWindows(update: (layout: WorkspaceLayoutV2) => WorkspaceLayoutV2) {
      setLayout((prev) => update(prev));
    }

    /** The project_save flow (dialog when no path exists). True when the
     * session has a saved project path afterwards. */
    async function saveProjectFlow(): Promise<boolean> {
      const current = stateRef.current;
      let path: string | null = null;
      if (!current?.project_path) {
        // Honor the header save-path field first (same source of truth as
        // the header save button); fall back to the save dialog.
        if (saveAsPath.trim()) {
          path = saveAsPath.trim();
        }
      }
      if (!current?.project_path && !path) {
        path = await saveFileOrType(
          {
            title: tr("Save project"),
            defaultPath: NEW_PROJECT_NAME,
            filters: [PROJECT_FILTER],
          },
          () =>
            requestPathField({
              title: tr("Save project"),
              label: tr("Save path"),
              description: tr("Choose a save location, or paste a full path."),
              placeholder: "/abs/path/to/panorama.panobella",
              confirmText: tr("Save"),
            }),
        );
        if (!path || !path.trim()) return false;
        path = path.trim();
      }
      const nextState = await appInvoke<ProjectStateResponse>("project_save", { path });
      applyProjectState(nextState);
      return !!stateRef.current?.project_path;
    }

    /** Queue `projectPath` as one pending job of the default batch
     * list next to the project (`<stem>.batch.json`); the backend command
     * creates the list when missing and de-duplicates the job. */
    async function sendProjectToBatch(
      projectPath: string,
      name: string | null,
    ): Promise<BatchListDetailResponse | null> {
      const normalized = projectPath.replace(/[/\\]+$/, "");
      const sep = Math.max(normalized.lastIndexOf("/"), normalized.lastIndexOf("\\"));
      const dir = sep > 0 ? normalized.substring(0, sep) : ".";
      const file = sep >= 0 ? normalized.substring(sep + 1) : normalized;
      const stem = file.includes(".") ? file.substring(0, file.lastIndexOf(".")) : file;
      const statePath = `${dir}/${stem}.batch.json`;
      const outputDir = `${dir}/${stem}`;
      const detail = await appInvoke<BatchListDetailResponse>("batch_list_add_project_job", {
        state_path: statePath,
        project_path: projectPath,
        output_dir: outputDir,
        name,
        // Carry the Create panel's main-output format so the batch job
        // renders the file type the user picked (PNG default).
        format: exportFormat,
      });
      setBatchListDetails([detail]);
      return detail;
    }

    /** After a successful send: open the Batch Stitcher surface unless the
     * preference says to close it (the "After sending projects…" pref).
     * The surface refreshes its lists on mount from the returned detail's
     * path. */
    function openBatchStitcherFor(_detail: BatchListDetailResponse): void {
      const closeWhenDone = stateRef.current?.preferences?.close_batch_stitcher_when_done === true;
      if (closeWhenDone) return;
      setTab("batch_stitcher");
    }

    async function stepDetailZoom(direction: "in" | "out" | "100") {
      const api = editorDetailApiRef.current;
      if (!api?.isActive?.()) return;
      const current = api.getZoom?.() ?? null;
      if (direction === "100") {
        await api.setZoom(1);
        return;
      }
      if (current === null) return;
      if (direction === "in") {
        const next = DETAIL_ZOOM_STEPS.find((step) => step > current);
        if (next !== undefined) await api.setZoom(next);
        return;
      }
      const previous = [...DETAIL_ZOOM_STEPS].reverse().find((step) => step < current);
      if (previous !== undefined) await api.setZoom(previous);
    }

    /** Pull a freshly started job into the store so the job list + the
     * progress dialog see it immediately (the event stream reconciles after). */
    async function pullStartedJob(jobId: string | null) {
      if (!jobId) return;
      try {
        const detail = await appInvoke<JobDetail>("job_get", { job_id: jobId });
        if (detail?.job) upsertJob(detail.job);
      } catch {
        /* the event stream will deliver the job */
      }
    }

    return {
      palette_open: () => setPaletteOpen(true),
      palette_close: () => setPaletteOpen(false),
      shortcuts_open: () => setShortcutsOpen(true),
      shortcuts_close: () => setShortcutsOpen(false),

      set_tab: (tab) => setTab(normalizeUiTabId(tab)),

      project_new: async () => {
        setError(null);
        try {
          if (!(await confirmDiscardDirty())) return;
          const nextState = await appInvoke<ProjectStateResponse>("project_new");
          applyProjectState(nextState);
          resetTransientUi();
          setTab("project_assistant");
        } catch (error) {
          setError(String(error));
        }
      },
      project_open_dialog: async () => {
        setError(null);
        try {
          if (!(await confirmDiscardDirty())) return;
          const path = await openFilesOrType(
            {
              title: tr("Open project"),
              multiple: false,
              filters: [PROJECT_FILTER],
            },
            () =>
              requestPathField({
                title: tr("Open project"),
                label: tr("Project path"),
                description: tr("Pick a project file, or paste a full path."),
                placeholder: "/abs/path/to/panorama.panobella",
                confirmText: tr("Open"),
              }),
          );
          if (!path || !path.trim()) return;
          const nextState = await appInvoke<ProjectStateResponse>("project_open", {
            path: path.trim(),
          });
          applyProjectState(nextState);
          resetTransientUi();
          setTab("project_assistant");
        } catch (error) {
          setError(String(error));
        }
      },
      project_save: async () => {
        setError(null);
        try {
          await saveProjectFlow();
        } catch (error) {
          setError(String(error));
        }
      },
      project_save_as: async () => {
        setError(null);
        try {
          const path = await saveFileOrType(
            {
              title: tr("Save project as"),
              defaultPath: NEW_PROJECT_NAME,
              filters: [PROJECT_FILTER],
            },
            () =>
              requestPathField({
                title: tr("Save project as"),
                label: tr("Save path"),
                placeholder: "/abs/path/to/panorama.panobella",
                confirmText: tr("Save"),
              }),
          );
          if (!path || !path.trim()) return;
          const nextState = await appInvoke<ProjectStateResponse>("project_save", {
            path: path.trim(),
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      apply_template: () => setTab("project_assistant"),
      save_as_template: async () => {
        setError(null);
        try {
          const project = stateRef.current?.project;
          if (!project || project.images.length === 0) {
            setError(tr("Nothing to save as a template — the project is empty."));
            return;
          }
          const picked = await pickSaveFile({
            title: tr("Save as Template..."),
            defaultPath: "template.panobella-template.json",
            filters: [{ name: "Panobella template", extensions: ["json"] }],
          });
          if (!picked) return;
          const name =
            picked
              .split(/[/\\]/)
              .pop()
              ?.replace(/\.json$/, "") ?? "template";
          const written = await appInvoke<string>("project_save_as_template", {
            path: picked,
            name,
          });
          // The written path in the status line is the confirmation.
          setError(tr("Template written: {path}", { path: written }));
        } catch (error) {
          setError(String(error));
        }
      },
      export_ptgui: async () => {
        setError(null);
        try {
          const project = stateRef.current?.project;
          if (!project || !project.camera_solution) {
            setError(tr("Align the project before exporting it to PTGui."));
            return;
          }
          const picked = await pickSaveFile({
            title: tr("Export PTGui Project..."),
            defaultPath: "panorama.pts",
            filters: [{ name: "PTGui project", extensions: ["pts"] }],
          });
          if (!picked) return;
          const written = await appInvoke<string>("project_export_ptgui", { path: picked });
          setError(tr("PTGui project written: {path}", { path: written }));
        } catch (error) {
          setError(String(error));
        }
      },
      reset_alignment: async () => {
        setError(null);
        try {
          const state = await appInvoke<ProjectStateResponse>("project_reset_alignment");
          applyProjectState(state);
        } catch (error) {
          setError(String(error));
        }
      },
      set_source_images_view: (view) => setSourceImagesView(view),
      reload_images_from_disk: async () => {
        setError(null);
        try {
          const state = await appInvoke<ProjectStateResponse>("project_reload_images");
          applyProjectState(state);
        } catch (error) {
          setError(String(error));
        }
      },
      images_add_dialog: async () => {
        setError(null);
        try {
          const input = await openFilesOrType(
            {
              title: tr("Add images"),
              multiple: true,
              // Image-only picker; the backend `project_add_images`
              // guard still rejects anything undecodable (paste-paths and
              // drag-drop skip the picker entirely).
              filters: [
                appIsMacLikePlatform()
                  ? {
                      ...IMAGE_PICKER_FILTER,
                      extensions: [...IMAGE_PICKER_FILTER.extensions, "heic", "heif"],
                    }
                  : IMAGE_PICKER_FILTER,
              ],
            },
            () =>
              requestTextBlock({
                title: tr("Add images"),
                label: tr("Image paths"),
                description: tr("Enter absolute image paths, one per line."),
                placeholder: "/abs/path/to/01.jpg\n/abs/path/to/02.jpg",
                validate: (value) => (!value.trim() ? tr("At least one path is required") : null),
                confirmText: tr("Add"),
              }),
          );
          if (!input) return;
          const paths = input
            .split(/\r?\n/g)
            .map((value) => value.trim())
            .filter((value) => value.length > 0);
          if (paths.length === 0) return;

          const oldCount = stateRef.current?.project?.images?.length ?? 0;
          const policy = addPolicyRef.current;
          const keepExisting =
            oldCount > 0 && !policy
              ? await confirmDialog({
                  title: tr("Keep existing alignment?"),
                  message: tr(
                    "This locks current images so newly imported images are aligned on top without moving the existing panorama.",
                  ),
                  confirmText: tr("Keep alignment"),
                  cancelText: tr("Re-align all"),
                  defaultAction: "confirm",
                })
              : false;
          const nextState = await appInvoke<ProjectStateResponse>("project_add_images", {
            paths,
            keep_existing_alignment: keepExisting,
          });
          applyProjectState(nextState);
          setSelectedImageIds(new Set());
          if (policy) policy.added(nextState);
          else setTab("source_images");
        } catch (error) {
          setError(String(error));
        }
      },
      project_append_dialog: async () => {
        setError(null);
        try {
          const incoming = await openFilesOrType(
            {
              title: tr("Append project"),
              multiple: false,
              filters: [PROJECT_FILTER],
            },
            () =>
              requestPathField({
                title: tr("Append project"),
                label: tr("Project path"),
                placeholder: "/abs/path/to/panorama.panobella",
                confirmText: tr("Append"),
              }),
          );
          if (!incoming || !incoming.trim()) return;
          const response = await appInvoke<AppendProjectResponse>("project_append_project", {
            incoming_project_path: incoming.trim(),
            rename_id_conflicts: true,
          });
          applyProjectState(response.state);
          setSelectedImageIds(new Set());
          setTab("source_images");
        } catch (error) {
          setError(String(error));
        }
      },
      project_align_to_reference_dialog: async () => {
        setError(null);
        try {
          const raw = await requestSingleField({
            title: tr("Align to reference"),
            label: tr("Reference image id"),
            description: tr("Uses the selected image pose as a fixed reference."),
            initialValue: "0",
            type: "number",
            validate: (value) => {
              const trimmed = value.trim();
              if (!trimmed) return tr("Reference image id is required");
              const nextId = Number.parseInt(trimmed, 10);
              if (!Number.isFinite(nextId) || nextId < 0) return tr("Invalid reference image id");
              return null;
            },
            confirmText: tr("Next"),
          });
          if (!raw) return;
          const id = Number.parseInt(raw.trim(), 10);
          if (!Number.isFinite(id) || id < 0) {
            setError(tr("Invalid reference image id"));
            return;
          }
          const lockExposure = await confirmDialog({
            title: tr("Lock exposure?"),
            message: tr("Lock exposure to the reference image as well?"),
            confirmText: tr("Lock exposure"),
            cancelText: tr("Do not lock"),
            defaultAction: "confirm",
          });
          const nextState = await appInvoke<ProjectStateResponse>("project_align_to_reference", {
            reference_image_id: id,
            lock_pose: true,
            lock_exposure: lockExposure,
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      job_align: async () => {
        setError(null);
        try {
          const dualFisheye = dualFisheyeRef.current;
          const jobId = await appInvoke<string>("job_start_align", {
            dual_fisheye: dualFisheye,
            fisheye_model: dualFisheye ? fisheyeModelRef.current : null,
          });
          await pullStartedJob(jobId);
        } catch (error) {
          setError(String(error));
        }
      },
      job_create: async (outPath?: string | null) => {
        setError(null);
        try {
          // Warn before creating with a stale solution.
          if (!(await staleGateRef.current("create"))) return;
          const start = (outDir: string) =>
            appInvoke<string>("job_start_create", {
              out_path: outPath ?? null,
              ...(outDir ? { out_dir: outDir } : null),
              qtvr_legacy: exportLegacyQtvr,
              format: exportFormat,
              individual_layers: exportIndividualLayers,
              format_options: {
                jpeg_quality: exportFormatOptions.jpegQuality,
                jpeg_chroma: exportFormatOptions.jpegChroma,
                tiff_bit_depth: exportFormatOptions.tiffBitDepth,
                tiff_compression: exportFormatOptions.tiffCompression,
                // "default" omits the field so project.output.dither governs;
                // explicit choices ride the validated intake.
                ...(exportFormatOptions.dither !== "default"
                  ? { dither: exportFormatOptions.dither }
                  : {}),
              },
            });
          const jobId = await start(appStoreApi.getState().exportOutDir).catch(async (error) => {
            // Never saved, and the photos' folder takes no files.
            if (!String(error).includes("export_folder_not_writable")) throw error;
            const folder = await pickOpenFolder({ title: tr("Choose output folder") });
            if (!folder) return null;
            appStoreApi.getState().setExportOutDir(folder);
            return start(folder);
          });
          if (!jobId) return;
          await pullStartedJob(jobId);
        } catch (error) {
          setError(String(error));
        }
      },
      // ---- Save/Send to Batch Stitcher (Project menu) ----
      save_and_send_to_batch_stitcher: async () => {
        setError(null);
        try {
          // Queuing starts a render — the same posture as Create.
          if (!(await staleGateRef.current("create"))) return;
          // The batch queue reads the project file from disk, so an unsaved
          // or dirty project must be saved first.
          const current = stateRef.current;
          if (!current?.project_path || current.dirty) {
            if (!(await saveProjectFlow())) return; // save was cancelled
          }
          const projectPath = stateRef.current?.project_path;
          if (!projectPath) return;
          const detail = await sendProjectToBatch(projectPath, null);
          if (!detail) return;
          openBatchStitcherFor(detail);
        } catch (error) {
          setError(String(error));
        }
      },
      send_temporary_copy_to_batch_stitcher: async () => {
        setError(null);
        try {
          if (!(await staleGateRef.current("create"))) return;
          // Queue a temp copy without touching the working
          // project (project_save_temporary_copy keeps the session path).
          const copyPath = await appInvoke<string>("project_save_temporary_copy");
          const detail = await sendProjectToBatch(copyPath, "temporary copy");
          if (!detail) return;
          openBatchStitcherFor(detail);
        } catch (error) {
          setError(String(error));
        }
      },
      undo: async () => {
        setError(null);
        try {
          applyProjectState(await stepHistory("project_undo"));
        } catch (error) {
          setError(String(error));
        }
      },
      redo: async () => {
        setError(null);
        try {
          applyProjectState(await stepHistory("project_redo"));
        } catch (error) {
          setError(String(error));
        }
      },
      sidebar_toggle: () =>
        setLayout((prev) => ({
          ...prev,
          sidebar: {
            ...prev.sidebar,
            visible: !prev.sidebar.visible,
          },
        })),
      sidebar_section_toggle: (section) =>
        setLayout((prev) => ({
          ...prev,
          sidebar: {
            ...prev.sidebar,
            sections: {
              ...prev.sidebar.sections,
              [section]: !prev.sidebar.sections[section],
            },
          },
        })),
      settings_open: () => setPreferencesOpen(true),
      layout_reset: () => setLayout(() => DEFAULT_WORKSPACE_LAYOUT),
      cp_table_toggle: () =>
        setLayout((prev) => ({
          ...prev,
          cp_table: { ...prev.cp_table, open: !prev.cp_table.open },
        })),
      windows_main: () =>
        updateWindows((layout) => ({
          ...layout,
          windows: closePtWindow(closePtWindow(layout.windows, "panorama_editor"), "detail_viewer"),
        })),
      window_toggle: (id) =>
        updateWindows((layout) => ({
          ...layout,
          windows: togglePtWindow(layout.windows, id),
        })),
      view_zoom: async (mode) => {
        try {
          await stepDetailZoom(mode);
        } catch (error) {
          setError(String(error));
        }
      },
      open_external_output: async () => {
        const output = latestOutputRef.current;
        if (!output) return;
        setError(null);
        try {
          await appInvoke("open_path", { path: output });
        } catch (error) {
          setError(String(error));
        }
      },
      set_ui_mode: async (mode) => {
        // Through the ui-mode gate; Simple mode lands on the Project
        // Assistant when the active panel is a hidden advanced one.
        const applied = await uiModeGateRef.current(mode);
        if (applied === "simple" && !isSimpleModePanel(tabRef.current)) setTab("project_assistant");
      },
      open_recent: () => setRecentOpen(true),
      restore_recovery_open: () => setRecoveryOpen(true),
      about_open: () => setAboutOpen(true),
      // Tools ▸ Batch Builder… opens the 2-step wizard window
      // instead of the expert grouping tab, which
      // stays reachable via the `?tab=batch_builder` route.
      batch_builder_open: () => appStoreApi.getState().setBatchBuilderWizardOpen(true),
      editor_detail_prev_source: async () => {
        await editorDetailApiRef.current?.prevSource();
      },
      editor_detail_next_source: async () => {
        await editorDetailApiRef.current?.nextSource();
      },
      editor_detail_set_zoom: async (zoom) => {
        await editorDetailApiRef.current?.setZoom(zoom);
      },
      images_remove_selected: async () => {
        const ids = Array.from(selectedImageIdsRef.current);
        if (ids.length === 0) return;
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_remove_images", {
            image_ids: ids,
          });
          applyProjectState(nextState);
          setSelectedImageIds(new Set());
        } catch (error) {
          setError(String(error));
        }
      },
      images_open_containing_folder: async () => {
        const selection = selectedImageIdsRef.current;
        if (selection.size !== 1) return;
        const project = stateRef.current?.project;
        const image = project?.images.find((img) => selection.has(img.id));
        if (!image) return;
        setError(null);
        try {
          await appInvoke("open_containing_folder", { path: image.image.path });
        } catch (error) {
          setError(String(error));
        }
      },
      images_select: (mode) => {
        const images = stateRef.current?.project?.images ?? [];
        if (mode === "all") {
          setSelectedImageIds(new Set(images.map((img) => img.id)));
        } else if (mode === "none") {
          setSelectedImageIds(new Set());
        } else if (mode === "included") {
          setSelectedImageIds(new Set(images.filter((img) => img.enabled).map((img) => img.id)));
        } else {
          setSelectedImageIds(new Set(images.filter((img) => !img.enabled).map((img) => img.id)));
        }
      },
      images_move_selected: async (delta) => {
        const selection = selectedImageIdsRef.current;
        if (selection.size !== 1) return;
        const images = stateRef.current?.project?.images ?? [];
        const [id] = Array.from(selection);
        const idx = images.findIndex((img) => img.id === id);
        const j = idx + delta;
        if (idx < 0 || j < 0 || j >= images.length) return;
        const order = images.map((img) => img.id);
        const tmp = order[idx];
        order[idx] = order[j];
        order[j] = tmp;
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_reorder_images", {
            new_order: order,
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      images_set_selected_included: async (included) => {
        const ids = Array.from(selectedImageIdsRef.current);
        if (ids.length === 0) return;
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_set_images_enabled", {
            image_ids: ids,
            enabled: included,
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      images_include_only_selected: async () => {
        const images = stateRef.current?.project?.images ?? [];
        const selected = selectedImageIdsRef.current;
        if (selected.size === 0 || images.length === 0) return;
        setError(null);
        try {
          // Two batch calls (one undo entry each): the documented interim
          // shape until a combined include-only command exists.
          const first = await appInvoke<ProjectStateResponse>("project_set_images_enabled", {
            image_ids: Array.from(selected),
            enabled: true,
          });
          applyProjectState(first);
          const complement = images.filter((img) => !selected.has(img.id)).map((img) => img.id);
          if (complement.length > 0) {
            const second = await appInvoke<ProjectStateResponse>("project_set_images_enabled", {
              image_ids: complement,
              enabled: false,
            });
            applyProjectState(second);
          }
        } catch (error) {
          setError(String(error));
        }
      },
      images_include_all_but_selected: async () => {
        const images = stateRef.current?.project?.images ?? [];
        const selected = selectedImageIdsRef.current;
        if (selected.size === 0 || images.length === 0) return;
        setError(null);
        try {
          const first = await appInvoke<ProjectStateResponse>("project_set_images_enabled", {
            image_ids: Array.from(selected),
            enabled: false,
          });
          applyProjectState(first);
          const complement = images.filter((img) => !selected.has(img.id)).map((img) => img.id);
          if (complement.length > 0) {
            const second = await appInvoke<ProjectStateResponse>("project_set_images_enabled", {
              image_ids: complement,
              enabled: true,
            });
            applyProjectState(second);
          }
        } catch (error) {
          setError(String(error));
        }
      },
      images_remove_excluded: async () => {
        const images = stateRef.current?.project?.images ?? [];
        const excluded = images.filter((img) => !img.enabled).map((img) => img.id);
        if (excluded.length === 0) return;
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_remove_images", {
            image_ids: excluded,
          });
          applyProjectState(nextState);
          setSelectedImageIds(new Set());
        } catch (error) {
          setError(String(error));
        }
      },
      images_sort: async () => {
        const images = stateRef.current?.project?.images ?? [];
        if (images.length < 2) return;
        const order = images
          .slice()
          .sort((a, b) => a.image.path.localeCompare(b.image.path))
          .map((img) => img.id);
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_reorder_images", {
            new_order: order,
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      images_reverse_order: async () => {
        const images = stateRef.current?.project?.images ?? [];
        if (images.length < 2) return;
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("project_reorder_images", {
            new_order: images.map((img) => img.id).reverse(),
          });
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      lens_database_open: () => setLensDatabaseOpen(true),
      camera_database_open: () => setCameraDatabaseOpen(true),
      batch_stitcher_open: () => setTab("batch_stitcher"),
      recipes_open: () => setRecipesOpen(true),
      numerical_transform_open: () => {
        // The PE window listens for this event and focuses its
        // Numerical transform section; opening the window first when
        // it is closed keeps the menu entry working from anywhere.
        updateWindows((layout) => ({
          ...layout,
          windows: openPtWindow(layout.windows, "panorama_editor"),
        }));
        window.setTimeout(() => {
          window.dispatchEvent(new CustomEvent("panobella:pe-numerical-transform"));
        }, 0);
      },
      help_open: openHelpId,
      help_for_tab: () => openHelpForTab(tabRef.current),

      // ---- Control Points menu + Project ▸ Optimize ----
      preview_open: async () => {
        // Warn before previewing with a stale solution.
        if (!(await staleGateRef.current("preview"))) return;
        updateWindows((layout) => ({
          ...layout,
          windows: togglePtWindow(layout.windows, "panorama_editor"),
        }));
      },
      project_optimize: async (initialize) => {
        setError(null);
        try {
          const jobId = await appInvoke<string>("optimizer_run", { initialize });
          await pullStartedJob(jobId);
          // Progress + the persisted solution arrive through the job events.
        } catch (error) {
          setError(String(error));
        }
      },
      cp_generate: async (scope) => {
        setError(null);
        try {
          /** Report what happened (the menu action is silent
           * otherwise); the CP panel's `cp_list` refetch picks the new
           * points up through the project-state change. */
          const cpCount = (state: ProjectStateResponse | null): number => {
            const points = state?.project.control_points?.points;
            return Array.isArray(points) ? points.length : 0;
          };
          const reportGenerated = (before: number, nextState: ProjectStateResponse) => {
            applyProjectState(nextState);
            const added = cpCount(nextState) - before;
            setError(
              added > 0
                ? tr("Generated {count} control points.", { count: added })
                : tr("No new control points were generated (all were duplicates or matched none)."),
            );
          };
          if (scope === "selected") {
            // Generate for every pair formed by the current selection.
            const ids = Array.from(selectedImageIdsRef.current).sort((a, b) => a - b);
            if (ids.length < 2) return;
            const pairs: Array<{ i: number; j: number }> = [];
            for (let a = 0; a < ids.length; a += 1) {
              for (let b = a + 1; b < ids.length; b += 1) {
                const i = ids[a];
                const j = ids[b];
                if (i != null && j != null) pairs.push({ i, j });
              }
            }
            if (pairs.length === 0) return;
            const before = cpCount(stateRef.current);
            const nextState = await appInvoke<ProjectStateResponse>("cp_assistant_regenerate", {
              pairs,
            });
            reportGenerated(before, nextState);
          } else {
            // All overlapping images: an empty pair list tells the backend to
            // generate for every overlapping pair (one alignment run already
            // matches them). The previous analyze → missing-pairs detour was
            // a silent no-op on projects with a healthy match graph: the
            // report lists pairs whose MATCHING failed, and those same pairs
            // cannot contribute generated points either.
            const before = cpCount(stateRef.current);
            const nextState = await appInvoke<ProjectStateResponse>("cp_assistant_regenerate", {
              pairs: [],
            });
            reportGenerated(before, nextState);
          }
        } catch (error) {
          setError(String(error));
        }
      },
      cp_delete_all: async () => {
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("cp_delete_all", {});
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      cp_delete_worst: async () => {
        setError(null);
        try {
          const nextState = await appInvoke<ProjectStateResponse>("cp_delete_worst", {});
          applyProjectState(nextState);
        } catch (error) {
          setError(String(error));
        }
      },
      cp_editor_pref_toggle: (pref) => {
        setCpEditorPreferences({ [pref]: !getCpEditorPreferences()[pref] });
      },
      cp_assistant_open: () => {
        // The Control Points panel (with Generate in the CP menu) is the
        // closest live host. The report UI itself has no entry yet.
        setTab("control_points");
      },

      // ---- Tools ▸ Panobella dialog hosts + Open Folder ----
      panobella_dialog_open: (id) => setPanobellaDialogOpen(id, true),
      open_project_folder: async () => {
        const projectPath = stateRef.current?.project_path;
        if (!projectPath) return;
        setError(null);
        try {
          await appInvoke("open_containing_folder", { path: projectPath });
        } catch (error) {
          setError(String(error));
        }
      },
      open_output_folder: async () => {
        const output = latestOutputRef.current;
        if (!output) return;
        setError(null);
        try {
          await appInvoke("open_containing_folder", { path: output });
        } catch (error) {
          setError(String(error));
        }
      },
    };
  }, [
    appStoreApi,
    applyProjectState,
    confirmDialog,
    confirmDiscardDirty,
    exportLegacyQtvr,
    exportFormat,
    exportIndividualLayers,
    exportFormatOptions,
    setSourceImagesView,
    dualFisheyeRef,
    editorDetailApiRef,
    fisheyeModelRef,
    latestOutputRef,
    requestPathField,
    requestSingleField,
    requestTextBlock,
    resetTransientUi,
    saveAsPath,
    setError,
    setAboutOpen,
    uiModeGateRef,
    setHelpId,
    setHelpOpen,
    setLayout,
    setPaletteOpen,
    setPreferencesOpen,
    setRecentOpen,
    setRecoveryOpen,
    setSelectedImageIds,
    selectedImageIdsRef,
    setLensDatabaseOpen,
    setCameraDatabaseOpen,
    setRecipesOpen,
    setPanobellaDialogOpen,
    upsertJob,
    setBatchListDetails,
    setShortcutsOpen,
    setTab,
    staleGateRef,
    addPolicyRef,
    stateRef,
    tabRef,
    tr,
  ]);
}
