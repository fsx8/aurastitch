import React from "react";
import { builtinCommands, isCommandEnabled } from "../../commands/builtin";
import type { CommandContext, CommandSnapshot } from "../../commands/types";
import type { DialogApi } from "../../components/dialogs/useDialogs";
import type { HelpId } from "../../help/registry";
import type { I18nVars } from "../../i18n";
import type { WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { appListen } from "../../runtime";
import {
  computeEffectiveKeymap,
  emptyKeymapOverrides,
  type KeymapOverridesV1,
} from "../../shortcuts/keymap";
import {
  eventToKeyCombo,
  routeNativeEditUndoToEditable,
  shouldIgnoreGlobalShortcut,
} from "../../shortcuts/keys";
import type { UiMode, UiModeTabId } from "../../uiMode";
import type { AppStoreActions, EditorDetailApi } from "../store";
import type { PanobellaProjectV1, BatchListDetailResponse, ProjectStateResponse } from "../types";
import { useAppCommandActions } from "./useAppCommandActions";

function enabledCount(project: PanobellaProjectV1) {
  return project.images.filter((image) => image.enabled).length;
}

type CommandDialogApi = Pick<DialogApi, "confirm" | "form">;
type PanelTab = CommandSnapshot["tabs"][number];

export function useAppCommandSystem(props: {
  tr: (key: string, vars?: I18nVars) => string;
  dialogs: CommandDialogApi;
  state: ProjectStateResponse | null;
  stateRef: React.MutableRefObject<ProjectStateResponse | null>;
  tab: UiModeTabId;
  tabRef: React.MutableRefObject<UiModeTabId>;
  tabs: PanelTab[];
  tabsRef: React.MutableRefObject<PanelTab[]>;
  layout: WorkspaceLayoutV2;
  layoutRef: React.MutableRefObject<WorkspaceLayoutV2>;
  paletteOpen: boolean;
  paletteOpenRef: React.MutableRefObject<boolean>;
  shortcutsOpen: boolean;
  shortcutsOpenRef: React.MutableRefObject<boolean>;
  dualFisheyeRef: React.MutableRefObject<boolean>;
  fisheyeModelRef: React.MutableRefObject<string>;
  editorDetailApi: EditorDetailApi;
  editorDetailApiRef: React.MutableRefObject<EditorDetailApi>;
  latestOutputRef: React.MutableRefObject<string | null>;
  /** Render-time output value (mirrors latestOutputRef.current). */
  latestKnownOutput: string | null;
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
  setError: (msg: string | null) => void;
  setSelectedImageIds: (value: Set<number>) => void;
  /** Current source-image selection (render snapshot; commands use the ref). */
  selectedImageIds: Set<number>;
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
  upsertJob: AppStoreActions["upsertJob"];
  resetTransientUi: () => void;
  saveAsPath: string;
  setBatchListDetails: (value: BatchListDetailResponse[]) => void;
  setTab: (tab: UiModeTabId) => void;
  setLayout: AppStoreActions["setLayout"];
  setPaletteOpen: (open: boolean) => void;
  setShortcutsOpen: (open: boolean) => void;
  setHelpId: (id: HelpId | null) => void;
  setHelpOpen: (open: boolean) => void;
  setPreferencesOpen: (open: boolean) => void;
  setRecentOpen: (value: boolean) => void;
  setRecoveryOpen: (value: boolean) => void;
  setAboutOpen: (value: boolean) => void;
  uiModeGateRef: React.MutableRefObject<(mode: UiMode) => Promise<UiMode | null>>;
  /** Stale-solution gate (AppShell owns the PtAlert UI). */
  staleGateRef: React.MutableRefObject<import("./useAppCommandActions").StaleGate>;
  addPolicyRef: React.RefObject<import("../addPhotosPolicy").AddPhotosPolicy>;
  keymapOverrides: KeymapOverridesV1;
  setKeymapOverrides: AppStoreActions["setKeymapOverrides"];
}) {
  const {
    tr,
    dialogs,
    state,
    stateRef,
    tab,
    tabRef,
    tabs,
    tabsRef,
    layout,
    layoutRef,
    paletteOpen,
    paletteOpenRef,
    shortcutsOpen,
    shortcutsOpenRef,
    dualFisheyeRef,
    fisheyeModelRef,
    editorDetailApi,
    editorDetailApiRef,
    latestOutputRef,
    latestKnownOutput,
    exportLegacyQtvr,
    exportFormat,
    exportIndividualLayers,
    exportFormatOptions,
    setSourceImagesView,
    applyProjectState,
    setError,
    setSelectedImageIds,
    selectedImageIds,
    selectedImageIdsRef,
    setLensDatabaseOpen,
    setCameraDatabaseOpen,
    setRecipesOpen,
    setPanobellaDialogOpen,
    upsertJob,
    resetTransientUi,
    saveAsPath,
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
    keymapOverrides,
    setKeymapOverrides,
  } = props;

  const editorZoom = (api: EditorDetailApi): number | null => api?.getZoom?.() ?? null;

  const getCommandSnapshot = React.useCallback((): CommandSnapshot => {
    const state = stateRef.current;
    const canAlign = !!state && enabledCount(state.project) >= 2;
    const undo = state?.undo;
    return {
      can_save: !!state?.dirty,
      can_align: canAlign,
      can_create: canAlign,
      can_undo: !!undo?.can_undo,
      can_redo: !!undo?.can_redo,
      tab: tabRef.current,
      tabs: tabsRef.current,
      sidebar_visible: !!layoutRef.current.sidebar.visible,
      palette_open: paletteOpenRef.current,
      shortcuts_open: shortcutsOpenRef.current,
      editor_detail_active: !!editorDetailApiRef.current?.isActive?.(),
      editor_visible_source_count: editorDetailApiRef.current?.visibleSourceCount?.() ?? 0,
      editor_zoom: editorZoom(editorDetailApiRef.current),
      has_output: latestOutputRef.current != null,
      recovery_available: !!state?.recovery_available,
      cp_table_open: layoutRef.current.cp_table.open,
      solution_stale: !!state?.solution_stale,
      selected_image_count:
        state?.project?.images.filter((img) => selectedImageIdsRef.current.has(img.id)).length ?? 0,
      images_count: state?.project?.images.length ?? 0,
      images_excluded_count: state?.project?.images.filter((img) => !img.enabled).length ?? 0,
      project_path: state?.project_path ?? null,
      has_camera_solution: !!state?.project?.camera_solution,
    };
  }, [
    editorDetailApiRef,
    latestOutputRef,
    layoutRef,
    paletteOpenRef,
    selectedImageIdsRef,
    shortcutsOpenRef,
    stateRef,
    tabRef,
    tabsRef,
  ]);

  const renderSnapshot = React.useMemo<CommandSnapshot>(() => {
    const canAlign = !!state && enabledCount(state.project) >= 2;
    const undo = state?.undo;
    return {
      can_save: !!state?.dirty,
      can_align: canAlign,
      can_create: canAlign,
      can_undo: !!undo?.can_undo,
      can_redo: !!undo?.can_redo,
      tab,
      tabs,
      sidebar_visible: layout.sidebar.visible,
      palette_open: paletteOpen,
      shortcuts_open: shortcutsOpen,
      editor_detail_active: !!editorDetailApi?.isActive?.(),
      editor_visible_source_count: editorDetailApi?.visibleSourceCount?.() ?? 0,
      editor_zoom: editorZoom(editorDetailApi),
      has_output: latestKnownOutput != null,
      recovery_available: !!state?.recovery_available,
      cp_table_open: layout.cp_table.open,
      solution_stale: !!state?.solution_stale,
      selected_image_count: selectedImageIds.size,
      images_count: state?.project?.images.length ?? 0,
      images_excluded_count: state?.project?.images.filter((img) => !img.enabled).length ?? 0,
      project_path: state?.project_path ?? null,
      has_camera_solution: !!state?.project?.camera_solution,
    };
  }, [
    editorDetailApi,
    latestKnownOutput,
    layout,
    paletteOpen,
    selectedImageIds,
    shortcutsOpen,
    state,
    tab,
    tabs,
  ]);

  const confirmDiscardDirty = React.useCallback(async () => {
    const current = stateRef.current;
    if (!current?.dirty) return true;
    const label = current.project_path ?? tr("Untitled project");
    return dialogs.confirm({
      title: tr("Unsaved changes"),
      message: tr("Switch away from {label}? Unsaved changes will be lost.", { label }),
      danger: true,
      confirmText: tr("Discard changes"),
      cancelText: tr("Cancel"),
      defaultAction: "cancel",
    });
  }, [dialogs, stateRef, tr]);

  const requestSingleField = React.useCallback(
    async (opts: {
      title: string;
      label: string;
      description?: string | null;
      initialValue?: string;
      placeholder?: string;
      confirmText?: string;
      type?: "text" | "number" | "textarea";
      validate?: (value: string) => string | null;
    }) => {
      const values = await dialogs.form({
        title: opts.title,
        description: opts.description,
        confirmText: opts.confirmText,
        fields: [
          {
            id: "value",
            label: opts.label,
            type: opts.type ?? "text",
            initialValue: opts.initialValue ?? "",
            placeholder: opts.placeholder,
            validate: opts.validate ? (value: string) => opts.validate!(value) : undefined,
          },
        ],
      });
      return values ? (values.value ?? "") : null;
    },
    [dialogs],
  );

  const requestPathField = React.useCallback(
    (opts: {
      title: string;
      label: string;
      description?: string | null;
      initialValue?: string;
      placeholder?: string;
      confirmText?: string;
    }) =>
      requestSingleField({
        ...opts,
        type: "text",
        validate: (value) => (!value.trim() ? tr("Path is required") : null),
      }),
    [requestSingleField, tr],
  );

  const requestTextBlock = React.useCallback(
    (opts: {
      title: string;
      label: string;
      description?: string | null;
      initialValue?: string;
      placeholder?: string;
      confirmText?: string;
      validate?: (value: string) => string | null;
    }) =>
      requestSingleField({
        ...opts,
        type: "textarea",
      }),
    [requestSingleField],
  );

  const commandActions = useAppCommandActions({
    tr,
    confirmDiscardDirty,
    requestPathField,
    requestSingleField,
    requestTextBlock,
    confirmDialog: dialogs.confirm,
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
    setSelectedImageIds,
    selectedImageIdsRef,
    setLensDatabaseOpen,
    setCameraDatabaseOpen,
    setRecipesOpen,
    setPanobellaDialogOpen,
    upsertJob,
    resetTransientUi,
    saveAsPath,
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
  });

  const commandCtx = React.useMemo<CommandContext>(
    () => ({
      getSnapshot: getCommandSnapshot,
      actions: commandActions,
    }),
    [getCommandSnapshot, commandActions],
  );

  const renderCommandCtx = React.useMemo<CommandContext>(
    () => ({
      getSnapshot: () => renderSnapshot,
      actions: commandActions,
    }),
    [commandActions, renderSnapshot],
  );

  const commands = React.useMemo(() => builtinCommands(), []);
  const effectiveKeymap = React.useMemo(
    () => computeEffectiveKeymap(commands, keymapOverrides),
    [commands, keymapOverrides],
  );
  const commandsById = React.useMemo(
    () => new Map(commands.map((command) => [command.id, command])),
    [commands],
  );

  React.useEffect(() => {
    let unlistenMenu: null | (() => void) = null;
    // If cleanup runs before appListen resolves, the late-arriving unlisten
    // must still be invoked (otherwise the listener leaks and every menu
    // event fires the handler once per leaked registration — the UX-review
    // F3 double-dialog root cause). Same pattern as useJobEvents.
    let disposed = false;
    appListen("menu://help.for_tab", () => {
      commandActions.help_for_tab();
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlistenMenu = fn;
        }
      })
      .catch(() => {
        unlistenMenu = null;
      });
    return () => {
      disposed = true;
      if (unlistenMenu) {
        unlistenMenu();
      }
    };
  }, [commandActions]);
  React.useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      if (paletteOpenRef.current || shortcutsOpenRef.current) return;
      if (shouldIgnoreGlobalShortcut(event)) return;
      const combo = eventToKeyCombo(event);
      if (!combo) return;
      const commandId = effectiveKeymap.keyToCommand[combo];
      if (!commandId) return;

      const command = commandsById.get(commandId);
      if (!command) return;
      if (!isCommandEnabled(command, commandCtx)) return;

      event.preventDefault();
      Promise.resolve(command.run(commandCtx)).catch(() => {});
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [commandCtx, commandsById, effectiveKeymap.keyToCommand, paletteOpenRef, shortcutsOpenRef]);

  const enabledById = React.useMemo(() => {
    const enabled: Record<string, boolean> = {};
    for (const command of commands) {
      enabled[command.id] = isCommandEnabled(command, renderCommandCtx);
    }
    return enabled;
  }, [commands, renderCommandCtx]);

  const runCommand = React.useCallback(
    async (commandId: string) => {
      const command = commandsById.get(commandId);
      if (!command) return;
      if (!isCommandEnabled(command, commandCtx)) return;
      try {
        await command.run(commandCtx);
      } catch (error: unknown) {
        setError(String(error));
      }
    },
    [commandCtx, commandsById, setError],
  );

  // Native menu items with a cmd/ id prefix (see build_app_menu in
  // src-tauri/src/app_runtime.rs) carry the command-system id as payload.
  React.useEffect(() => {
    let unlistenCommandMenu: null | (() => void) = null;
    // Disposed-flag race guard: without it, StrictMode's dev double-mount (or
    // one fast runCommand identity change) leaks a listener per re-run and one
    // menu press opens one dialog per leaked listener (UX-review F3).
    let disposed = false;
    appListen<string>("menu://command", (event) => {
      // Edit ▸ Undo/Redo (native Cmd/Ctrl+Z / Cmd+Shift+Z / Cmd+Y
      // accelerators) must stay LOCAL while a text/number field has focus —
      // the menu event arrives before the webview ever sees the chord.
      if (routeNativeEditUndoToEditable(event.payload)) return;
      void runCommand(event.payload);
    })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlistenCommandMenu = fn;
        }
      })
      .catch(() => {
        unlistenCommandMenu = null;
      });
    return () => {
      disposed = true;
      if (unlistenCommandMenu) {
        unlistenCommandMenu();
      }
    };
  }, [runCommand]);

  const bindShortcut = React.useCallback(
    (combo: string, commandId: string) => {
      setKeymapOverrides((prev: KeymapOverridesV1) => ({
        ...prev,
        overrides: {
          ...prev.overrides,
          [combo]: commandId,
        },
      }));
    },
    [setKeymapOverrides],
  );

  const unbindShortcut = React.useCallback(
    (combo: string) => {
      setKeymapOverrides((prev: KeymapOverridesV1) => ({
        ...prev,
        overrides: {
          ...prev.overrides,
          [combo]: null,
        },
      }));
    },
    [setKeymapOverrides],
  );

  const resetShortcuts = React.useCallback(() => {
    setKeymapOverrides(emptyKeymapOverrides());
  }, [setKeymapOverrides]);

  return {
    confirmDiscardDirty,
    commandActions,
    commands,
    effectiveKeymap,
    enabledById,
    runCommand,
    bindShortcut,
    unbindShortcut,
    resetShortcuts,
  };
}
