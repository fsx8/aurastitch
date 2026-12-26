import {
  DEFAULT_PT_WINDOWS,
  normalizePtWindows,
  type PtWindowsState,
} from "../workbench/shell/windowsSlice";

export type WorkspaceSidebarSections = {
  workflow: boolean;
  recent_projects: boolean;
  jobs: boolean;
  preferences: boolean;
};

export type WorkspaceLayoutV1 = {
  version: 1;
  sidebar: {
    visible: boolean;
    width_px: number;
    sections: WorkspaceSidebarSections;
  };
};

/**
 * v2: adds the PtWindow frames (Panorama Editor / Detail Viewer) and
 * the Control Points table dock state. Sidebar fields carry over from v1.
 */
export type WorkspaceLayoutV2 = {
  version: 2;
  sidebar: {
    visible: boolean;
    width_px: number;
    sections: WorkspaceSidebarSections;
  };
  windows: PtWindowsState;
  cp_table: {
    open: boolean;
    height_px: number;
  };
};

const WORKSPACE_LAYOUT_STORAGE_KEY = "aurastitch.workspace_layout";
const CP_TABLE_MIN_HEIGHT_PX = 96;
const CP_TABLE_MAX_HEIGHT_PX = 480;
const CP_TABLE_DEFAULT_HEIGHT_PX = 200;

export const DEFAULT_WORKSPACE_LAYOUT: WorkspaceLayoutV2 = {
  version: 2,
  sidebar: {
    visible: true,
    width_px: 280,
    sections: {
      workflow: true,
      recent_projects: true,
      jobs: true,
      preferences: true,
    },
  },
  windows: DEFAULT_PT_WINDOWS,
  cp_table: {
    open: false,
    height_px: CP_TABLE_DEFAULT_HEIGHT_PX,
  },
};

const SIDEBAR_WIDTH_STEP_PX = 4;
const SIDEBAR_WIDTH_MIN_PX = 220;
const SIDEBAR_WIDTH_MAX_PX = 520;

type WorkspaceLayoutInput = Partial<WorkspaceLayoutV2> & {
  sidebar?: Partial<WorkspaceLayoutV2["sidebar"]> & {
    sections?: Partial<WorkspaceLayoutV2["sidebar"]["sections"]>;
  };
  sidebar_visible?: boolean;
  sidebar_width_px?: number;
  sections?: Partial<WorkspaceLayoutV2["sidebar"]["sections"]>;
  windows?: unknown;
  cp_table?: Partial<WorkspaceLayoutV2["cp_table"]>;
};

function clampSidebarWidthPx(w: number): number {
  if (!Number.isFinite(w)) return DEFAULT_WORKSPACE_LAYOUT.sidebar.width_px;
  const snapped = Math.round(w / SIDEBAR_WIDTH_STEP_PX) * SIDEBAR_WIDTH_STEP_PX;
  return Math.max(SIDEBAR_WIDTH_MIN_PX, Math.min(SIDEBAR_WIDTH_MAX_PX, snapped));
}

export function clampCpTableHeightPx(h: number): number {
  if (!Number.isFinite(h)) return CP_TABLE_DEFAULT_HEIGHT_PX;
  return Math.max(CP_TABLE_MIN_HEIGHT_PX, Math.min(CP_TABLE_MAX_HEIGHT_PX, Math.round(h)));
}

function normalizeSidebar(input: WorkspaceLayoutInput): WorkspaceLayoutV2["sidebar"] {
  const sidebar: Partial<WorkspaceLayoutV2["sidebar"]> =
    input.sidebar && typeof input.sidebar === "object" ? input.sidebar : {};
  const rawSections =
    sidebar.sections && typeof sidebar.sections === "object"
      ? sidebar.sections
      : input.sections && typeof input.sections === "object"
        ? input.sections
        : {};
  const sections: Partial<WorkspaceSidebarSections> = rawSections;
  return {
    visible:
      typeof sidebar.visible === "boolean"
        ? sidebar.visible
        : typeof input.sidebar_visible === "boolean"
          ? input.sidebar_visible
          : DEFAULT_WORKSPACE_LAYOUT.sidebar.visible,
    width_px: clampSidebarWidthPx(
      typeof sidebar.width_px === "number"
        ? sidebar.width_px
        : typeof input.sidebar_width_px === "number"
          ? input.sidebar_width_px
          : NaN,
    ),
    sections: {
      workflow:
        typeof sections.workflow === "boolean"
          ? sections.workflow
          : DEFAULT_WORKSPACE_LAYOUT.sidebar.sections.workflow,
      recent_projects:
        typeof sections.recent_projects === "boolean"
          ? sections.recent_projects
          : DEFAULT_WORKSPACE_LAYOUT.sidebar.sections.recent_projects,
      jobs:
        typeof sections.jobs === "boolean"
          ? sections.jobs
          : DEFAULT_WORKSPACE_LAYOUT.sidebar.sections.jobs,
      preferences:
        typeof sections.preferences === "boolean"
          ? sections.preferences
          : DEFAULT_WORKSPACE_LAYOUT.sidebar.sections.preferences,
    },
  };
}

function normalizeCpTable(input: WorkspaceLayoutInput): WorkspaceLayoutV2["cp_table"] {
  const cp: Partial<WorkspaceLayoutV2["cp_table"]> =
    input.cp_table && typeof input.cp_table === "object" ? input.cp_table : {};
  return {
    open: cp.open === true,
    height_px: clampCpTableHeightPx(typeof cp.height_px === "number" ? cp.height_px : NaN),
  };
}

/**
 * Migrate any persisted layout (v2, v1, or the legacy v0 flat shape) into v2.
 * v1 layouts keep their sidebar fields and pick up default windows/dock state.
 */
export function migrateWorkspaceLayout(input: unknown): WorkspaceLayoutV2 {
  const layout = input as WorkspaceLayoutInput | null;

  if (layout && typeof layout === "object" && layout.version === 2) {
    return {
      version: 2,
      sidebar: normalizeSidebar(layout),
      windows: normalizePtWindows(layout.windows),
      cp_table: normalizeCpTable(layout),
    };
  }

  if (layout && typeof layout === "object") {
    // v1 and the legacy v0-ish flat shape share the same sidebar fields.
    return {
      version: 2,
      sidebar: normalizeSidebar(layout),
      windows: DEFAULT_PT_WINDOWS,
      cp_table: DEFAULT_WORKSPACE_LAYOUT.cp_table,
    };
  }

  return DEFAULT_WORKSPACE_LAYOUT;
}

export function loadWorkspaceLayout(storage: Pick<Storage, "getItem">): WorkspaceLayoutV2 {
  try {
    const raw = storage.getItem(WORKSPACE_LAYOUT_STORAGE_KEY);
    if (!raw) return DEFAULT_WORKSPACE_LAYOUT;
    return migrateWorkspaceLayout(JSON.parse(raw));
  } catch {
    return DEFAULT_WORKSPACE_LAYOUT;
  }
}

export function saveWorkspaceLayout(storage: Pick<Storage, "setItem">, layout: WorkspaceLayoutV2) {
  storage.setItem(WORKSPACE_LAYOUT_STORAGE_KEY, JSON.stringify(layout));
}
