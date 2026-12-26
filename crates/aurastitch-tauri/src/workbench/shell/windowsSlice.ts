/**
 * PtWindow frame state. Pure reducers over the persisted
 * `WorkspaceLayoutV2.windows` slice — PE/DV geometry, z-order and open flag
 * survive restarts through workspaceLayout persistence.
 */

export type PtWindowId = "panorama_editor" | "detail_viewer";

export type PtWindowFrame = {
  open: boolean;
  x: number;
  y: number;
  width: number;
  height: number;
  /** Monotonic focus counter; the highest z renders on top. */
  z: number;
};

export type PtWindowsState = Record<PtWindowId, PtWindowFrame>;

export const PT_WINDOW_MIN_WIDTH = 240;
export const PT_WINDOW_MIN_HEIGHT = 140;

export const DEFAULT_PT_WINDOWS: PtWindowsState = {
  panorama_editor: { open: false, x: 48, y: 56, width: 560, height: 380, z: 1 },
  detail_viewer: { open: false, x: 640, y: 120, width: 360, height: 320, z: 2 },
};

function clampNumber(value: number, min: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.round(value));
}

export function nextTopZ(windows: PtWindowsState): number {
  return Math.max(windows.panorama_editor.z, windows.detail_viewer.z, 0) + 1;
}

export function openPtWindow(windows: PtWindowsState, id: PtWindowId): PtWindowsState {
  const z = nextTopZ(windows);
  return { ...windows, [id]: { ...windows[id], open: true, z } };
}

export function closePtWindow(windows: PtWindowsState, id: PtWindowId): PtWindowsState {
  return { ...windows, [id]: { ...windows[id], open: false } };
}

export function togglePtWindow(windows: PtWindowsState, id: PtWindowId): PtWindowsState {
  return windows[id].open ? closePtWindow(windows, id) : openPtWindow(windows, id);
}

export function focusPtWindow(windows: PtWindowsState, id: PtWindowId): PtWindowsState {
  if (!windows[id].open) return windows;
  const top = nextTopZ(windows);
  if (windows[id].z === top - 1) return windows;
  return { ...windows, [id]: { ...windows[id], z: top } };
}

export function movePtWindow(
  windows: PtWindowsState,
  id: PtWindowId,
  x: number,
  y: number,
): PtWindowsState {
  return {
    ...windows,
    [id]: { ...windows[id], x: clampNumber(x, -1000), y: clampNumber(y, -1000) },
  };
}

export function resizePtWindow(
  windows: PtWindowsState,
  id: PtWindowId,
  width: number,
  height: number,
): PtWindowsState {
  return {
    ...windows,
    [id]: {
      ...windows[id],
      width: clampNumber(width, PT_WINDOW_MIN_WIDTH),
      height: clampNumber(height, PT_WINDOW_MIN_HEIGHT),
    },
  };
}

/** Normalize a persisted windows slice back into a valid state. */
export function normalizePtWindows(input: unknown): PtWindowsState {
  const source = (input ?? {}) as Partial<Record<PtWindowId, Partial<PtWindowFrame>>>;
  const normalizeFrame = (id: PtWindowId): PtWindowFrame => {
    const raw = source[id] ?? {};
    return {
      open: raw.open === true,
      x: Number.isFinite(raw.x) ? Number(raw.x) : DEFAULT_PT_WINDOWS[id].x,
      y: Number.isFinite(raw.y) ? Number(raw.y) : DEFAULT_PT_WINDOWS[id].y,
      width: clampNumber(Number(raw.width), PT_WINDOW_MIN_WIDTH),
      height: clampNumber(Number(raw.height), PT_WINDOW_MIN_HEIGHT),
      z: Number.isFinite(raw.z) ? Number(raw.z) : DEFAULT_PT_WINDOWS[id].z,
    };
  };
  return {
    panorama_editor: normalizeFrame("panorama_editor"),
    detail_viewer: normalizeFrame("detail_viewer"),
  };
}
