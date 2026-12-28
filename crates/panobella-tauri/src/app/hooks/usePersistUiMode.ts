import React from "react";
import { appInvoke } from "../../runtime";
import type { UiMode } from "../../uiMode";
import { normalizePreferences } from "../preferences";
import { useAppStoreApi, type AppStoreActions } from "../store";
import type { PreferencesV1, ProjectStateResponse, SettingsPreferencesResponse } from "../types";

type UsePersistUiModeArgs = {
  prefsDraft: PreferencesV1 | null;
  projectState: ProjectStateResponse | null;
  setPrefsDraft: AppStoreActions["setPrefsDraft"];
  setProjectState: AppStoreActions["setProjectState"];
  setError: (message: string | null) => void;
};

export function usePersistUiMode({
  prefsDraft,
  projectState,
  setPrefsDraft,
  setProjectState,
  setError,
}: UsePersistUiModeArgs) {
  const storeApi = useAppStoreApi();
  return React.useCallback(
    async (nextMode: UiMode) => {
      // Read the store at call time: a warning acknowledgement may have
      // updated the draft after this callback's render closure was created
      // (the mode-switch settle sequence persists the ack and the mode).
      const store = storeApi.getState();
      const currentPrefs = normalizePreferences(
        store.prefsDraft ??
          store.projectState?.preferences ??
          prefsDraft ??
          projectState?.preferences,
      );
      if (currentPrefs.ui_mode === nextMode) return;

      const nextPrefs = { ...currentPrefs, ui_mode: nextMode };
      setPrefsDraft(nextPrefs);
      setProjectState((prev) => (prev ? { ...prev, preferences: nextPrefs } : prev));

      try {
        const settings = await appInvoke<SettingsPreferencesResponse>("settings_set_preferences", {
          preferences: nextPrefs,
        });
        // Keep the optimistic setting when an older/mock runtime acknowledges the
        // mutation without returning the settings envelope. Production runtimes
        // return this envelope, but mode switching must not roll back on a
        // successful write because a harness omitted it.
        const persisted = normalizePreferences(settings?.preferences ?? nextPrefs);
        setPrefsDraft(persisted);
        setProjectState((prev) =>
          prev
            ? {
                ...prev,
                preferences: persisted,
                preferences_sources: settings.preferences_sources ?? prev.preferences_sources,
                managed_defaults_path: settings.managed_defaults_path ?? prev.managed_defaults_path,
                managed_defaults_warnings:
                  settings.managed_defaults_warnings ?? prev.managed_defaults_warnings,
              }
            : prev,
        );
      } catch (error: unknown) {
        setPrefsDraft(currentPrefs);
        setProjectState((prev) => (prev ? { ...prev, preferences: currentPrefs } : prev));
        setError(String(error));
      }
    },
    [prefsDraft, projectState, setError, setPrefsDraft, setProjectState, storeApi],
  );
}
