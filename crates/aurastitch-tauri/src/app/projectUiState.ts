import type { UiModeTabId } from "../uiMode";

/**
 * Refine tool ids follow the panel hosts (Preview / Control Points /
 * Exposure / Image Parameters). Older persisted values migrate in
 * `normalizeRefineTool`.
 *
 * The refine-inspector chips (and the `compareMode` /
 * `expanded_inspector_sections` persisted state) retired with their surfaces —
 * the Panorama Editor window hosts the tools now. `RefineToolId` remains for
 * the tab-id classification only; the persisted `active_refine_tool` /
 * `compare_mode` / `expanded_inspector_sections` keys from older versions are
 * simply ignored by the v1 reader (documented migration: no key reuse).
 */
export type RefineToolId = "preview" | "control_points" | "exposure" | "image_parameters";

export type ProjectUiStateV1 = {
  version: 1;
  export: {
    legacy_qtvr: boolean;
    latest_output_path: string | null;
  };
};

export const DEFAULT_PROJECT_UI_STATE: ProjectUiStateV1 = {
  version: 1,
  export: {
    legacy_qtvr: false,
    latest_output_path: null,
  },
};

const VALID_REFINE_TOOLS = new Set<RefineToolId>([
  "preview",
  "control_points",
  "exposure",
  "image_parameters",
]);

export function projectUiStateStorageKey(projectKey: string) {
  return `aurastitch.project_ui.${projectKey}`;
}

export function isRefineToolTab(tab: UiModeTabId): tab is RefineToolId {
  return VALID_REFINE_TOOLS.has(tab as RefineToolId);
}

export function migrateProjectUiState(input: unknown): ProjectUiStateV1 {
  const state = input as Partial<ProjectUiStateV1> | null;
  const legacyExport = (state as { exportLegacyQtvr?: unknown } | null)?.exportLegacyQtvr;
  const nextExport: Partial<ProjectUiStateV1["export"]> =
    state?.export && typeof state.export === "object" ? state.export : {};

  return {
    version: 1,
    export: {
      legacy_qtvr:
        typeof nextExport.legacy_qtvr === "boolean"
          ? nextExport.legacy_qtvr
          : typeof legacyExport === "boolean"
            ? legacyExport
            : DEFAULT_PROJECT_UI_STATE.export.legacy_qtvr,
      latest_output_path:
        typeof nextExport.latest_output_path === "string"
          ? nextExport.latest_output_path.trim() || null
          : DEFAULT_PROJECT_UI_STATE.export.latest_output_path,
    },
    // `operations_open` (retired with the tray removal) is simply
    // dropped on read — retired persisted keys are never reused.
  };
}

export function loadProjectUiState(
  storage: Pick<Storage, "getItem">,
  projectKey: string,
): ProjectUiStateV1 {
  try {
    const raw = storage.getItem(projectUiStateStorageKey(projectKey));
    if (!raw) {
      return DEFAULT_PROJECT_UI_STATE;
    }
    return migrateProjectUiState(JSON.parse(raw));
  } catch {
    return DEFAULT_PROJECT_UI_STATE;
  }
}

export function saveProjectUiState(
  storage: Pick<Storage, "setItem">,
  projectKey: string,
  state: ProjectUiStateV1,
) {
  storage.setItem(projectUiStateStorageKey(projectKey), JSON.stringify(state));
}
