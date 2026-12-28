import type { UiMode } from "../../uiMode";

export type ThemePref = "dark" | "light" | "system";
export type AccentPref = "blue" | "pink" | "orange";

export type PreferencesV1 = {
  version: number;
  language: string;
  ui_mode: UiMode;
  /** The new main window (`workbench/picture`) in place of the panels. */
  picture_window: boolean;
  /** UI theme; null until picked, which follows the system. */
  theme: ThemePref | null;
  /** Accent color; null until picked, which is blue. */
  accent: AccentPref | null;
  /** Acknowledged "do not show again" warnings keyed by warning id. */
  warning_acknowledgements: Record<string, string>;
  /** Close/leave the Batch Stitcher after "Save and
   * send". null keeps the default (leave it open). */
  close_batch_stitcher_when_done: boolean | null;
  gpu_default: "off" | "on" | "if_available" | "specific";
  gpu_device_id: string | null;
  cache_dir: string | null;
  scratch_dir: string | null;
  cache_max_mb: number;
  preview_preset: "fast" | "balanced" | "high";
  thread_count: { mode: "auto" } | { mode: "manual"; count: number };
  autosave_enabled: boolean;
  autosave_interval_sec: number;
  autosave_keep_n: number;
  project_backup_keep_n: number;
  monitor_color_preview: {
    mode: "off" | "automatic" | "manual";
    manual_profile: string | null;
    per_monitor_profiles: Record<string, string>;
  };
  hooks: {
    enabled: boolean;
    acknowledged_risks: boolean;
    allow_user_config: boolean;
    allow_project_config: boolean;
  };
};

export type MonitorSummaryResponse = {
  key: string;
  name: string;
  position: [number, number];
  size: [number, number];
  scale_factor: number;
};

export type MonitorPreviewStatusResponse = {
  current_monitor: MonitorSummaryResponse | null;
  available_monitors: MonitorSummaryResponse[];
  mode: "off" | "automatic" | "manual";
  resolved_source: string;
  resolved_profile_path: string | null;
  resolved_profile_description: string | null;
  applied: boolean;
  warnings: string[];
};

export type SettingsPreferencesResponse = {
  preferences: PreferencesV1;
  preferences_sources?: Record<string, "default" | "managed" | "user">;
  managed_defaults_path?: string | null;
  managed_defaults_warnings?: string[];
};
