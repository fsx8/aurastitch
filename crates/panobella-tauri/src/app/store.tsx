import React from "react";
import { useStore } from "zustand";
import { createStore, type StoreApi } from "zustand/vanilla";
import type { HelpId } from "../help/registry";
import { loadWorkspaceLayout, type WorkspaceLayoutV2 } from "../layout/workspaceLayout";
import {
  emptyKeymapOverrides,
  loadKeymapOverrides,
  type KeymapOverridesV1,
} from "../shortcuts/keymap";
import type { UiModeTabId } from "../uiMode";
import { PANOBELLA_DIALOG_IDS, type PanobellaDialogId } from "../workbench/shell/panobellaDialogs";
import { loadExportChoice, saveExportChoice } from "./exportPreference";
import { normalizePreferences } from "./preferences";
import type {
  BatchListDetailResponse,
  CacheStatsResponse,
  ControlPointAssistantReportV1,
  GpuDeviceInfo,
  JobDetail,
  JobSummary,
  MetadataFixPreviewResponse,
  MonitorPreviewStatusResponse,
  PoorFitNotice,
  PreferencesV1,
  ProjectStateResponse,
  RecoveryPointResponse,
  RecipeSummary,
} from "./types";

export type EditorDetailApi = null | {
  isActive: () => boolean;
  visibleSourceCount: () => number;
  /** Current detail zoom multiplier, or null when unknown. */
  getZoom?: () => number | null;
  prevSource: () => Promise<void>;
  nextSource: () => Promise<void>;
  setZoom: (z: number) => Promise<void>;
};

type Updater<T> = T | ((prev: T) => T);

function resolveUpdater<T>(value: Updater<T>, prev: T): T {
  return typeof value === "function" ? (value as (current: T) => T)(prev) : value;
}

function initialKeymapOverrides(): KeymapOverridesV1 {
  try {
    return loadKeymapOverrides(localStorage);
  } catch {
    return emptyKeymapOverrides();
  }
}

function initialLayout(): WorkspaceLayoutV2 {
  try {
    return loadWorkspaceLayout(localStorage);
  } catch {
    return loadWorkspaceLayout({
      getItem: () => null,
    });
  }
}

export type AppStoreState = {
  projectState: ProjectStateResponse | null;
  error: string | null;
  recoveryPoints: RecoveryPointResponse[];
  cacheStats: CacheStatsResponse | null;
  cacheLastCheck: { corrupt: number; missing_meta: number } | null;
  jobs: JobSummary[];
  selectedJobId: string | null;
  selectedJobDetail: JobDetail | null;
  /** Poor-fit notice from the latest align job (null = none). */
  poorFitNotice: PoorFitNotice | null;
  builtinRecipes: RecipeSummary[];
  recipeLastChanged: string | null;
  recipeFilePath: string;
  tab: UiModeTabId;
  pathsText: string;
  selectedImageIds: Set<number>;
  exportOutPath: string;
  /** Folder chosen for a never-saved project whose photo folder takes no files. */
  exportOutDir: string;
  exportLegacyQtvr: boolean;
  /** Main-output format for the Create flow. */
  exportFormat: "png" | "png16" | "jpeg" | "tiff" | "exr" | "jxl" | "jxl16" | "jp2" | "psd" | "psb";
  /** Individual-layers bundle next to the main output. */
  exportIndividualLayers: boolean;
  /** Per-format output options (JPEG quality, TIFF depth/compression, dither). */
  exportFormatOptions: {
    jpegQuality: number;
    /** JPEG chroma subsampling (4:4:4 = full colour). */
    jpegChroma: "444" | "422" | "420";
    tiffBitDepth: 8 | 16;
    tiffCompression: "none" | "lzw" | "zip";
    /** 8-bit output dithering; "default" omits the format_options field. */
    dither: "default" | "none" | "ordered" | "floyd-steinberg";
  };
  /** Source Images panel display mode (thumbnail or list). */
  sourceImagesView: "list" | "thumbnails";
  metadataFixPath: string;
  metadataFixPreview: MetadataFixPreviewResponse | null;
  saveAsPath: string;
  prefsDraft: PreferencesV1 | null;
  monitorPreviewStatus: MonitorPreviewStatusResponse | null;
  batchListDetails: BatchListDetailResponse[];
  sessionRestoreEnabled: boolean;
  gpuDevices: GpuDeviceInfo[];
  gpuDevicesError: string | null;
  // Settles true once the startup adapter enumeration resolved (success or
  // error) so the Preferences GPU section can show "no adapters" honestly
  // without flashing during the async enumeration.
  gpuDevicesLoaded: boolean;
  dropActive: boolean;
  dualFisheye: boolean;
  fisheyeModel: string;
  cpAssistReport: ControlPointAssistantReportV1 | null;
  cpAssistBusy: boolean;
  paletteOpen: boolean;
  shortcutsOpen: boolean;
  helpOpen: boolean;
  helpId: HelpId | null;
  keymapOverrides: KeymapOverridesV1;
  layout: WorkspaceLayoutV2;
  editorDetailApi: EditorDetailApi;
  recentOpen: boolean;
  recoveryOpen: boolean;
  aboutOpen: boolean;
  /** Lens Database dialog: open state, shared by the Tools menu and the Lens Settings panel. */
  lensDatabaseOpen: boolean;
  /** Camera Database dialog: open state, shared by the Tools menu and the Lens Settings panel. */
  cameraDatabaseOpen: boolean;
  /** Batch Builder wizard window: open state for Tools ▸ Batch Builder… */
  batchBuilderWizardOpen: boolean;
  /** Recipes window (Tools \u25b8 Panobella rehost of the old assistant recipes block). */
  recipesOpen: boolean;
  /**
   * Tools ▸ Panobella dialog hosts: open flags for the seven
   * extension-tool dialogs (Job History, Diagnostics, External Tools, Hooks,
   * Plugins & Adapters, Cache, Fix Output Metadata).
   */
  panobellaDialogsOpen: Record<PanobellaDialogId, boolean>;
};

export type AppStoreActions = {
  setProjectState: (value: Updater<ProjectStateResponse | null>) => void;
  applyProjectState: (nextState: ProjectStateResponse) => void;
  setError: (error: string | null) => void;
  setRecoveryPoints: (recoveryPoints: RecoveryPointResponse[]) => void;
  setCacheStats: (cacheStats: CacheStatsResponse | null) => void;
  setCacheLastCheck: (value: { corrupt: number; missing_meta: number } | null) => void;
  setJobs: (value: Updater<JobSummary[]>) => void;
  /** Upsert one job summary by id (fresh job pulls). */
  upsertJob: (job: JobSummary) => void;
  setSelectedJobId: (jobId: string | null) => void;
  setSelectedJobDetail: (detail: JobDetail | null) => void;
  setPoorFitNotice: (value: PoorFitNotice | null) => void;
  setBuiltinRecipes: (recipes: RecipeSummary[]) => void;
  setLensDatabaseOpen: (value: boolean) => void;
  setCameraDatabaseOpen: (value: boolean) => void;
  setBatchBuilderWizardOpen: (value: boolean) => void;
  setRecipesOpen: (value: boolean) => void;
  setRecipeLastChanged: (value: string | null) => void;
  setRecipeFilePath: (value: string) => void;
  setPanobellaDialogOpen: (id: PanobellaDialogId, open: boolean) => void;
  setTab: (tab: UiModeTabId) => void;
  setPathsText: (value: string) => void;
  setSelectedImageIds: (value: Updater<Set<number>>) => void;
  setExportOutPath: (value: string) => void;
  setExportOutDir: (exportOutDir: string) => void;
  setExportLegacyQtvr: (value: Updater<boolean>) => void;
  setExportFormat: (
    format: "png" | "png16" | "jpeg" | "tiff" | "exr" | "jxl" | "jxl16" | "jp2" | "psd" | "psb",
  ) => void;
  setExportIndividualLayers: (value: boolean) => void;
  setExportFormatOptions: (value: {
    jpegQuality: number;
    /** JPEG chroma subsampling (4:4:4 = full colour). */
    jpegChroma: "444" | "422" | "420";
    tiffBitDepth: 8 | 16;
    tiffCompression: "none" | "lzw" | "zip";
    /** 8-bit output dithering; "default" omits the format_options field. */
    dither: "default" | "none" | "ordered" | "floyd-steinberg";
  }) => void;
  setSourceImagesView: (view: "list" | "thumbnails") => void;
  setMetadataFixPath: (value: Updater<string>) => void;
  setMetadataFixPreview: (value: MetadataFixPreviewResponse | null) => void;
  setSaveAsPath: (value: string) => void;
  setPrefsDraft: (value: Updater<PreferencesV1 | null>) => void;
  setMonitorPreviewStatus: (value: MonitorPreviewStatusResponse | null) => void;
  setBatchListDetails: (value: BatchListDetailResponse[]) => void;
  setSessionRestoreEnabled: (value: boolean) => void;
  setGpuDevices: (value: GpuDeviceInfo[]) => void;
  setGpuDevicesError: (value: string | null) => void;
  setGpuDevicesLoaded: (value: boolean) => void;
  setDropActive: (value: boolean) => void;
  setDualFisheye: (value: Updater<boolean>) => void;
  setFisheyeModel: (value: string) => void;
  setCpAssistReport: (value: ControlPointAssistantReportV1 | null) => void;
  setCpAssistBusy: (value: boolean) => void;
  setPaletteOpen: (value: Updater<boolean>) => void;
  setShortcutsOpen: (value: Updater<boolean>) => void;
  setHelpOpen: (value: boolean) => void;
  setHelpId: (value: HelpId | null) => void;
  setKeymapOverrides: (value: Updater<KeymapOverridesV1>) => void;
  setLayout: (value: Updater<WorkspaceLayoutV2>) => void;
  setEditorDetailApi: (value: EditorDetailApi) => void;
  setRecentOpen: (value: boolean) => void;
  setRecoveryOpen: (value: boolean) => void;
  setAboutOpen: (value: boolean) => void;
  resetTransientUi: () => void;
};

export type AppStore = AppStoreState & AppStoreActions;
export type AppStoreApi = StoreApi<AppStore>;

export function createAppStore() {
  return createStore<AppStore>()((set) => ({
    projectState: null,
    error: null,
    recoveryPoints: [],
    cacheStats: null,
    cacheLastCheck: null,
    jobs: [],
    selectedJobId: null,
    selectedJobDetail: null,
    poorFitNotice: null,
    builtinRecipes: [],
    recipeLastChanged: null,
    recipeFilePath: "",
    tab: "project_assistant",
    pathsText: "",
    selectedImageIds: new Set<number>(),
    exportOutPath: "",
    exportOutDir: "",
    exportLegacyQtvr: false,
    ...loadExportChoice(),
    sourceImagesView: "list",
    metadataFixPath: "",
    metadataFixPreview: null,
    saveAsPath: "",
    prefsDraft: null,
    monitorPreviewStatus: null,
    batchListDetails: [],
    sessionRestoreEnabled: true,
    gpuDevices: [],
    gpuDevicesError: null,
    gpuDevicesLoaded: false,
    dropActive: false,
    dualFisheye: false,
    fisheyeModel: "ricoh_theta",
    cpAssistReport: null,
    cpAssistBusy: false,
    paletteOpen: false,
    shortcutsOpen: false,
    helpOpen: false,
    helpId: null,
    keymapOverrides: initialKeymapOverrides(),
    layout: initialLayout(),
    editorDetailApi: null,
    recentOpen: false,
    recoveryOpen: false,
    aboutOpen: false,
    lensDatabaseOpen: false,
    cameraDatabaseOpen: false,
    batchBuilderWizardOpen: false,
    recipesOpen: false,
    panobellaDialogsOpen: Object.fromEntries(
      PANOBELLA_DIALOG_IDS.map((id) => [id, false]),
    ) as Record<PanobellaDialogId, boolean>,

    setProjectState: (value) =>
      set((store) => ({ projectState: resolveUpdater(value, store.projectState) })),
    applyProjectState: (projectState) =>
      set((store) => {
        // Image ids are positional and get renumbered by remove/reorder
        // (project_reorder_images rewrites ids in place). Carry the
        // selection across by path so follow-up per-image actions don't
        // silently hit a different image; paths that no longer resolve
        // drop out.
        let selectedImageIds = store.selectedImageIds;
        const previous = store.projectState?.project?.images;
        const next = projectState.project?.images;
        if (selectedImageIds.size > 0 && previous && next) {
          const oldPathById = new Map(previous.map((img) => [img.id, img.image.path]));
          const newIdByPath = new Map(next.map((img) => [img.image.path, img.id]));
          const carried = new Set<number>();
          for (const id of selectedImageIds) {
            const path = oldPathById.get(id);
            const newId = path != null ? newIdByPath.get(path) : undefined;
            if (newId != null) carried.add(newId);
          }
          selectedImageIds = carried;
        }
        return {
          projectState,
          selectedImageIds,
          prefsDraft: normalizePreferences(projectState.preferences),
        };
      }),
    setError: (error) => set({ error }),
    setRecoveryPoints: (recoveryPoints) => set({ recoveryPoints }),
    setCacheStats: (cacheStats) => set({ cacheStats }),
    setCacheLastCheck: (cacheLastCheck) => set({ cacheLastCheck }),
    setJobs: (value) => set((store) => ({ jobs: resolveUpdater(value, store.jobs) })),
    upsertJob: (job) =>
      set((store) => {
        const idx = store.jobs.findIndex((candidate) => candidate.id === job.id);
        if (idx === -1) return { jobs: [job, ...store.jobs] };
        const next = store.jobs.slice();
        next[idx] = job;
        return { jobs: next };
      }),
    setSelectedJobId: (selectedJobId) => set({ selectedJobId }),
    setSelectedJobDetail: (selectedJobDetail) => set({ selectedJobDetail }),
    setPoorFitNotice: (poorFitNotice) => set({ poorFitNotice }),
    setBuiltinRecipes: (builtinRecipes) => set({ builtinRecipes }),
    setLensDatabaseOpen: (lensDatabaseOpen) => set({ lensDatabaseOpen }),
    setCameraDatabaseOpen: (cameraDatabaseOpen) => set({ cameraDatabaseOpen }),
    setBatchBuilderWizardOpen: (batchBuilderWizardOpen) => set({ batchBuilderWizardOpen }),
    setRecipesOpen: (recipesOpen) => set({ recipesOpen }),
    setRecipeLastChanged: (recipeLastChanged) => set({ recipeLastChanged }),
    setRecipeFilePath: (recipeFilePath) => set({ recipeFilePath }),
    setPanobellaDialogOpen: (id, open) =>
      set((store) => ({ panobellaDialogsOpen: { ...store.panobellaDialogsOpen, [id]: open } })),
    setTab: (tab) => set({ tab }),
    setPathsText: (pathsText) => set({ pathsText }),
    setSelectedImageIds: (value) =>
      set((store) => ({ selectedImageIds: resolveUpdater(value, store.selectedImageIds) })),
    setExportOutPath: (exportOutPath) => set({ exportOutPath }),
    setExportOutDir: (exportOutDir) => set({ exportOutDir }),
    setExportLegacyQtvr: (value) =>
      set((store) => ({ exportLegacyQtvr: resolveUpdater(value, store.exportLegacyQtvr) })),
    setExportFormat: (exportFormat) => {
      saveExportChoice({ exportFormat });
      set({ exportFormat });
    },
    setExportIndividualLayers: (exportIndividualLayers) => {
      saveExportChoice({ exportIndividualLayers });
      set({ exportIndividualLayers });
    },
    setExportFormatOptions: (exportFormatOptions) => {
      saveExportChoice({ exportFormatOptions });
      set({ exportFormatOptions });
    },
    setSourceImagesView: (sourceImagesView) => set({ sourceImagesView }),
    setMetadataFixPath: (value) =>
      set((store) => ({ metadataFixPath: resolveUpdater(value, store.metadataFixPath) })),
    setMetadataFixPreview: (metadataFixPreview) => set({ metadataFixPreview }),
    setSaveAsPath: (saveAsPath) => set({ saveAsPath }),
    setPrefsDraft: (value) =>
      set((store) => ({ prefsDraft: resolveUpdater(value, store.prefsDraft) })),
    setMonitorPreviewStatus: (monitorPreviewStatus) => set({ monitorPreviewStatus }),
    setBatchListDetails: (batchListDetails) => set({ batchListDetails }),
    setSessionRestoreEnabled: (sessionRestoreEnabled) => set({ sessionRestoreEnabled }),
    setGpuDevices: (gpuDevices) => set({ gpuDevices }),
    setGpuDevicesError: (gpuDevicesError) => set({ gpuDevicesError }),
    setGpuDevicesLoaded: (gpuDevicesLoaded) => set({ gpuDevicesLoaded }),
    setDropActive: (dropActive) => set({ dropActive }),
    setDualFisheye: (value) =>
      set((store) => ({ dualFisheye: resolveUpdater(value, store.dualFisheye) })),
    setFisheyeModel: (fisheyeModel) => set({ fisheyeModel }),
    setCpAssistReport: (cpAssistReport) => set({ cpAssistReport }),
    setCpAssistBusy: (cpAssistBusy) => set({ cpAssistBusy }),
    setPaletteOpen: (value) =>
      set((store) => ({ paletteOpen: resolveUpdater(value, store.paletteOpen) })),
    setShortcutsOpen: (value) =>
      set((store) => ({ shortcutsOpen: resolveUpdater(value, store.shortcutsOpen) })),
    setHelpOpen: (helpOpen) => set({ helpOpen }),
    setHelpId: (helpId) => set({ helpId }),
    setKeymapOverrides: (value) =>
      set((store) => ({ keymapOverrides: resolveUpdater(value, store.keymapOverrides) })),
    setLayout: (value) => set((store) => ({ layout: resolveUpdater(value, store.layout) })),
    setEditorDetailApi: (editorDetailApi) => set({ editorDetailApi }),
    setRecentOpen: (recentOpen) => set({ recentOpen }),
    setRecoveryOpen: (recoveryOpen) => set({ recoveryOpen }),
    setAboutOpen: (aboutOpen) => set({ aboutOpen }),
    resetTransientUi: () =>
      // Called on every project open/new: without it, per-project state
      // (notably the picked export path, which the backend honors verbatim)
      // leaks into the next project.
      set({
        error: null,
        selectedImageIds: new Set<number>(),
        batchListDetails: [],
        cpAssistReport: null,
        dropActive: false,
        metadataFixPreview: null,
        metadataFixPath: "",
        exportOutPath: "",
        exportOutDir: "",
        poorFitNotice: null,
      }),
  }));
}

const AppStoreContext = React.createContext<AppStoreApi | null>(null);

export function AppStoreProvider(props: { children: React.ReactNode }) {
  const [store] = React.useState(createAppStore);
  return <AppStoreContext.Provider value={store}>{props.children}</AppStoreContext.Provider>;
}

export function useAppStore<T>(selector: (store: AppStore) => T): T {
  const store = React.useContext(AppStoreContext);
  if (!store) {
    throw new Error("useAppStore must be used within AppStoreProvider");
  }
  return useStore(store, selector);
}

/** Raw store handle for call-time reads (store.getState()) inside event
 * handlers — a render closure would see a stale draft (ack/mode race). */
export function useAppStoreApi(): AppStoreApi {
  const store = React.useContext(AppStoreContext);
  if (!store) {
    throw new Error("useAppStoreApi must be used within AppStoreProvider");
  }
  return store;
}
