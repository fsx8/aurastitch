/**
 * Control Points editor preferences ("Control Points"
 * menu): the four CP-editor toggles plus the magnifier loupe settings.
 *
 * The menu toggles and the Preferences "CP Editor" tab bind to the same
 * store. Persisted in localStorage
 * (app-wide, session-scoped backend preferences would overweight view aids;
 * the removeImagesConfirmPreference pattern).
 */
import { useSyncExternalStore } from "react";

const STORAGE_KEY = "aurastitch.cpEditor.v1";

export type CpEditorPreferencesV1 = {
  /** Jump to the next pair after adding a control point ("Auto jump"). */
  auto_jump: boolean;
  /** Pan both zoom panes together ("Link scrollbars"). */
  link_scrollbars: boolean;
  /** A click in one pane immediately adds the CP (same spot in the other
   * pane) instead of requiring two clicks ("Auto add"). */
  auto_add: boolean;
  /** Display-level contrast normalization in the zoom panes + loupe
   * ("Auto contrast"; a CSS-approximation, view-only). */
  auto_contrast: boolean;
  /** Magnifier loupe source-px box size. */
  loupe_size_px: number;
  /** Magnifier loupe magnification factor (default 3x). */
  loupe_magnification: number;
};

/** CP Editor preference defaults. */
export const DEFAULT_CP_EDITOR_PREFERENCES: CpEditorPreferencesV1 = {
  auto_jump: true,
  link_scrollbars: true,
  auto_add: true,
  auto_contrast: true,
  loupe_size_px: 31,
  loupe_magnification: 3,
};

type StoredShape = Partial<CpEditorPreferencesV1>;

let cached: CpEditorPreferencesV1 | null = null;
const listeners = new Set<() => void>();

function readStored(): CpEditorPreferencesV1 {
  if (cached) return cached;
  let parsed: StoredShape = {};
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) parsed = JSON.parse(raw) as StoredShape;
  } catch {
    parsed = {};
  }
  cached = { ...DEFAULT_CP_EDITOR_PREFERENCES, ...pickBooleans(parsed) };
  return cached;
}

function pickBooleans(parsed: StoredShape): StoredShape {
  const out: StoredShape = {};
  for (const key of [
    "auto_jump",
    "link_scrollbars",
    "auto_add",
    "auto_contrast",
  ] as const) {
    if (typeof parsed[key] === "boolean") out[key] = parsed[key];
  }
  if (typeof parsed.loupe_size_px === "number" && parsed.loupe_size_px >= 5 && parsed.loupe_size_px <= 201) {
    out.loupe_size_px = Math.round(parsed.loupe_size_px);
  }
  if (
    typeof parsed.loupe_magnification === "number" &&
    parsed.loupe_magnification >= 1 &&
    parsed.loupe_magnification <= 12
  ) {
    out.loupe_magnification = parsed.loupe_magnification;
  }
  return out;
}

function writeStored(next: CpEditorPreferencesV1): void {
  cached = next;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage unavailable: keep the in-memory value for this session.
  }
  for (const listener of listeners) listener();
}

export function getCpEditorPreferences(): CpEditorPreferencesV1 {
  return readStored();
}

export function setCpEditorPreferences(patch: Partial<CpEditorPreferencesV1>): void {
  writeStored({ ...readStored(), ...patch });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** React binding for the CP editor preferences. */
export function useCpEditorPreferences(): CpEditorPreferencesV1 {
  return useSyncExternalStore(subscribe, getCpEditorPreferences, getCpEditorPreferences);
}
