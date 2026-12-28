import React from "react";
import { appInvoke } from "../../runtime";
import { normalizePreferences } from "../preferences";
import { useAppStoreApi } from "../store";
import type { PreferencesV1, ProjectStateResponse, SettingsPreferencesResponse } from "../types";

type UseWarningAckArgs = {
  prefsDraft: PreferencesV1 | null;
  projectState: ProjectStateResponse | null;
  setPrefsDraft: (value: PreferencesV1) => void;
  setProjectState: (
    updater: (prev: ProjectStateResponse | null) => ProjectStateResponse | null,
  ) => void;
  setError: (message: string | null) => void;
};

/**
 * "Do not show again" persistence for `PtAlert`. The acknowledgement
 * value records the message fingerprint, so a changed warning can ask again.
 * Persists through `settings_set_preferences` with the same optimistic
 * update/rollback flow as the ui_mode preference.
 */
export function useWarningAck(warningId: string, args: UseWarningAckArgs) {
  const { prefsDraft, projectState, setPrefsDraft, setProjectState, setError } = args;
  const storeApi = useAppStoreApi();

  const effective = React.useMemo(
    () => normalizePreferences(prefsDraft ?? projectState?.preferences),
    [prefsDraft, projectState?.preferences],
  );

  const acknowledged = React.useMemo(() => {
    const stored = effective.warning_acknowledgements[warningId];
    return stored != null && stored.length > 0;
  }, [effective.warning_acknowledgements, warningId]);

  const acknowledge = React.useCallback(
    async (fingerprint?: string) => {
      // Call-time store read — concurrent preference writes (e.g. the
      // mode-switch settle: mode switch + acknowledgement) must compose, not race.
      const store = storeApi.getState();
      const currentPrefs = normalizePreferences(
        store.prefsDraft ??
          store.projectState?.preferences ??
          prefsDraft ??
          projectState?.preferences,
      );
      const nextPrefs: PreferencesV1 = {
        ...currentPrefs,
        warning_acknowledgements: {
          ...currentPrefs.warning_acknowledgements,
          [warningId]: fingerprint ?? "1",
        },
      };
      setPrefsDraft(nextPrefs);
      setProjectState((prev) => (prev ? { ...prev, preferences: nextPrefs } : prev));

      try {
        const settings = await appInvoke<SettingsPreferencesResponse>("settings_set_preferences", {
          preferences: nextPrefs,
        });
        const persisted = normalizePreferences(settings?.preferences ?? nextPrefs);
        setPrefsDraft(persisted);
        setProjectState((prev) => (prev ? { ...prev, preferences: persisted } : prev));
      } catch (error: unknown) {
        setPrefsDraft(currentPrefs);
        setProjectState((prev) => (prev ? { ...prev, preferences: currentPrefs } : prev));
        setError(String(error));
      }
    },
    [
      prefsDraft,
      projectState?.preferences,
      setError,
      setPrefsDraft,
      setProjectState,
      storeApi,
      warningId,
    ],
  );

  return { acknowledged, acknowledge };
}
