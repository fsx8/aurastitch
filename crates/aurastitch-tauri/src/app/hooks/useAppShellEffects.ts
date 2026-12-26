import React from "react";
import { saveWorkspaceLayout, type WorkspaceLayoutV2 } from "../../layout/workspaceLayout";
import { appInvoke } from "../../runtime";
import { saveKeymapOverrides, type KeymapOverridesV1 } from "../../shortcuts/keymap";
import type { AppStoreActions } from "../store";
import type { GpuDeviceInfo } from "../types";

type UseAppShellEffectsArgs = {
  locale: string;
  preferredLanguage: string;
  setLocale: (locale: string) => void;
  exportOutPath: string;
  setMetadataFixPath: AppStoreActions["setMetadataFixPath"];
  sessionRestoreEnabled: boolean | undefined;
  setSessionRestoreEnabled: (value: boolean) => void;
  setGpuDevices: (value: GpuDeviceInfo[]) => void;
  setGpuDevicesError: (value: string | null) => void;
  setGpuDevicesLoaded: (value: boolean) => void;
  layout: WorkspaceLayoutV2;
  keymapOverrides: KeymapOverridesV1;
};

export function useAppShellEffects({
  locale,
  preferredLanguage,
  setLocale,
  exportOutPath,
  setMetadataFixPath,
  sessionRestoreEnabled,
  setSessionRestoreEnabled,
  setGpuDevices,
  setGpuDevicesError,
  setGpuDevicesLoaded,
  layout,
  keymapOverrides,
}: UseAppShellEffectsArgs) {
  React.useEffect(() => {
    if (preferredLanguage !== locale) {
      setLocale(preferredLanguage);
    }
  }, [locale, preferredLanguage, setLocale]);

  React.useEffect(() => {
    if (!exportOutPath.trim()) {
      return;
    }
    setMetadataFixPath((prev) => (prev.trim() ? prev : exportOutPath));
  }, [exportOutPath, setMetadataFixPath]);

  React.useEffect(() => {
    setSessionRestoreEnabled(sessionRestoreEnabled ?? true);
  }, [sessionRestoreEnabled, setSessionRestoreEnabled]);

  React.useEffect(() => {
    appInvoke<GpuDeviceInfo[]>("settings_list_gpu_devices")
      .then((devices) => {
        setGpuDevices(devices);
        setGpuDevicesError(null);
      })
      .catch((error) => {
        setGpuDevices([]);
        setGpuDevicesError(String(error));
      })
      .finally(() => {
        setGpuDevicesLoaded(true);
      });
  }, [setGpuDevices, setGpuDevicesError, setGpuDevicesLoaded]);

  React.useEffect(() => {
    saveWorkspaceLayout(localStorage, layout);
  }, [layout]);

  React.useEffect(() => {
    saveKeymapOverrides(localStorage, keymapOverrides);
  }, [keymapOverrides]);
}
