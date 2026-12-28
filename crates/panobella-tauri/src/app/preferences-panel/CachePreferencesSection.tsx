import type { TranslateFn } from "../../i18n";
import { appInvoke } from "../runtime";
import type { CacheRepairResponse, CacheStatsResponse, PreferencesV1 } from "../types";
import { PreferenceSourceBadge, type PreferenceSources, type UpdatePreferences } from "./shared";

export function CachePreferencesSection(props: {
  preferences: PreferencesV1;
  updatePreferences: UpdatePreferences;
  cacheStats: CacheStatsResponse | null;
  setCacheStats: (value: CacheStatsResponse | null) => void;
  cacheLastCheck: { corrupt: number; missing_meta: number } | null;
  setCacheLastCheck: (value: { corrupt: number; missing_meta: number } | null) => void;
  preferenceSources: PreferenceSources;
  onError: (message: string | null) => void;
  tr: TranslateFn;
}) {
  const { preferences, tr } = props;

  return (
    <>
      <label className="text-base-content/70 text-xs">
        {tr("Cache max (MB)")}
        <PreferenceSourceBadge source={props.preferenceSources.cache_max_mb} tr={tr} />
        <input
          className="mt-1 w-full"
          type="number"
          value={preferences.cache_max_mb}
          onChange={(event) =>
            props.updatePreferences((current) => ({
              ...current,
              cache_max_mb: Number(event.target.value),
            }))
          }
        />
      </label>

      {props.cacheStats ? (
        <div className="text-base-content/60 text-[11px] whitespace-pre-wrap">
          {tr("Cache: {mb} MB", {
            mb: (props.cacheStats.total_bytes / (1024 * 1024)).toFixed(1),
          })}
          {"\n"}
          {tr("Dir: {dir}", { dir: props.cacheStats.cache_dir })}
        </div>
      ) : null}

      {props.cacheLastCheck ? (
        <div className="text-base-content/60 text-[11px]">
          {tr("Last check: corrupt={corrupt}, missing_meta={missing_meta}", {
            corrupt: props.cacheLastCheck.corrupt,
            missing_meta: props.cacheLastCheck.missing_meta,
          })}
        </div>
      ) : null}

      <div className="flex flex-wrap gap-2">
        <button
          onClick={async () => {
            try {
              props.setCacheStats(await appInvoke<CacheStatsResponse>("cache_stats"));
            } catch (error) {
              props.onError(String(error));
            }
          }}
        >
          {tr("Refresh cache")}
        </button>
        <button
          onClick={async () => {
            try {
              props.setCacheStats(
                await appInvoke<CacheStatsResponse>("cache_prune", {
                  max_mb: preferences.cache_max_mb,
                }),
              );
            } catch (error) {
              props.onError(String(error));
            }
          }}
        >
          {tr("Prune to max")}
        </button>
        <button
          onClick={async () => {
            try {
              const repair = await appInvoke<CacheRepairResponse>("cache_repair");
              props.setCacheLastCheck({
                corrupt: repair?.report?.corrupt?.length ?? 0,
                missing_meta: repair?.report?.missing_meta ?? 0,
              });
              props.setCacheStats(await appInvoke<CacheStatsResponse>("cache_stats"));
            } catch (error) {
              props.onError(String(error));
            }
          }}
        >
          {tr("Repair cache")}
        </button>
      </div>
    </>
  );
}
