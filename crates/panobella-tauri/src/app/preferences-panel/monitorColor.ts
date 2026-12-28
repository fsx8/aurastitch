import type { PreferencesV1 } from "../types";

export function setCurrentMonitorOverride(
  preferences: PreferencesV1,
  currentMonitorKey: string,
  rawValue: string,
): PreferencesV1 {
  const nextProfiles = { ...preferences.monitor_color_preview.per_monitor_profiles };
  const value = rawValue.trim();

  if (value) {
    nextProfiles[currentMonitorKey] = value;
  } else {
    delete nextProfiles[currentMonitorKey];
  }

  return {
    ...preferences,
    monitor_color_preview: {
      ...preferences.monitor_color_preview,
      per_monitor_profiles: nextProfiles,
    },
  };
}

export function clearCurrentMonitorOverride(
  preferences: PreferencesV1,
  currentMonitorKey: string,
): PreferencesV1 {
  const nextProfiles = { ...preferences.monitor_color_preview.per_monitor_profiles };
  delete nextProfiles[currentMonitorKey];

  return {
    ...preferences,
    monitor_color_preview: {
      ...preferences.monitor_color_preview,
      per_monitor_profiles: nextProfiles,
    },
  };
}
