import { normalizeLocale } from "../i18n";
import { normalizeUiMode } from "../uiMode";
import type { PreferencesV1, AccentPref, ThemePref } from "./types";

function normalizeThemePref(value: unknown): ThemePref | null {
  return value === "dark" || value === "light" || value === "system" ? value : null;
}

function normalizeAccentPref(value: unknown): AccentPref | null {
  return value === "blue" || value === "pink" || value === "orange" ? value : null;
}

function defaultPreferences(): PreferencesV1 {
  return {
    version: 1,
    language: "en",
    ui_mode: "simple",
    picture_window: false,
    theme: null,
    accent: null,
    warning_acknowledgements: {},
    close_batch_stitcher_when_done: null,
    gpu_default: "if_available",
    gpu_device_id: null,
    cache_dir: null,
    scratch_dir: null,
    cache_max_mb: 1024,
    preview_preset: "balanced",
    thread_count: { mode: "auto" },
    autosave_enabled: true,
    autosave_interval_sec: 30,
    autosave_keep_n: 50,
    project_backup_keep_n: 25,
    monitor_color_preview: {
      mode: "automatic",
      manual_profile: null,
      per_monitor_profiles: {},
    },
    hooks: {
      enabled: false,
      acknowledged_risks: false,
      allow_user_config: true,
      allow_project_config: false,
    },
  };
}

export function normalizePreferences(
  prefs: Partial<PreferencesV1> | null | undefined,
): PreferencesV1 {
  const defaults = defaultPreferences();
  const hasStoredUiMode = !!prefs && Object.prototype.hasOwnProperty.call(prefs, "ui_mode");
  return {
    ...defaults,
    ...(prefs ?? {}),
    language: normalizeLocale(
      (prefs as Partial<PreferencesV1> | null | undefined)?.language ?? defaults.language,
    ),
    ui_mode: normalizeUiMode(
      hasStoredUiMode
        ? (prefs as Partial<PreferencesV1> | null | undefined)?.ui_mode
        : prefs
          ? "advanced"
          : defaults.ui_mode,
    ),
    picture_window: prefs?.picture_window === true,
    theme: normalizeThemePref(prefs?.theme),
    accent: normalizeAccentPref(prefs?.accent),
    warning_acknowledgements: {
      ...(prefs?.warning_acknowledgements ?? {}),
    },
    gpu_device_id: prefs?.gpu_device_id?.trim() || null,
    scratch_dir: prefs?.scratch_dir?.trim() || null,
    thread_count:
      prefs?.thread_count?.mode === "manual"
        ? {
            mode: "manual",
            count: Math.max(
              1,
              Number(("count" in prefs.thread_count ? prefs.thread_count.count : 1) || 1),
            ),
          }
        : { mode: "auto" },
    monitor_color_preview: {
      ...defaults.monitor_color_preview,
      ...(prefs?.monitor_color_preview ?? {}),
      per_monitor_profiles: { ...(prefs?.monitor_color_preview?.per_monitor_profiles ?? {}) },
    },
    hooks: {
      ...defaults.hooks,
      ...(prefs?.hooks ?? {}),
    },
  };
}
