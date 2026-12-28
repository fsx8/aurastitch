import type {
  LensGroupStatusV1,
  LensGroupV1,
  LensProfileBindingV1,
  LensProfileV1,
} from "../../../app/types";
import type { TrFn } from "./types";

type LensProfilesBindingsSectionProps = {
  tr: TrFn;
  selectedProfile: LensProfileV1 | null;
  profiles: LensProfileV1[];
  lensGroups: LensGroupV1[];
  bindings: Record<string, LensProfileBindingV1 | undefined>;
  statusByLensGroupId: Map<string, LensGroupStatusV1>;
  outOfSyncLensGroupIds: string[];
  sourceLabel: (source?: string | null) => string;
  onApplySelectedToAll: () => void;
  onReapplyOutOfSync: () => void;
  onApplyProfileToLensGroup: (lensGroupId: string, profileId: string, locked: boolean) => void;
  onReapplyLensGroupBinding: (lensGroupId: string) => void;
  onToggleLensGroupLock: (lensGroupId: string, profileId: string, locked: boolean) => void;
};

export function LensProfilesBindingsSection(props: LensProfilesBindingsSectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <div className="text-base-content font-semibold">Apply To Lens Groups</div>
        <div className="flex flex-wrap gap-2">
          <button
            className="btn btn-sm"
            disabled={!props.selectedProfile}
            onClick={props.onApplySelectedToAll}
          >
            {props.tr("Apply selected to all")}
          </button>
          <button
            className="btn btn-sm"
            disabled={props.outOfSyncLensGroupIds.length === 0}
            onClick={props.onReapplyOutOfSync}
          >
            {props.tr("Reapply out-of-sync")}
          </button>
        </div>
      </div>
      {props.lensGroups.length === 0 ? (
        <div className="text-base-content/50 text-sm">(no lens groups in this project)</div>
      ) : (
        <div className="flex flex-col gap-2">
          {props.lensGroups.map((lensGroup) => {
            const lensGroupId = String(lensGroup.id ?? "");
            const binding = props.bindings[lensGroupId];
            const rowStatus = props.statusByLensGroupId.get(lensGroupId);
            const boundProfileId = String(binding?.profile_id ?? "");
            const selectValue =
              boundProfileId || (props.selectedProfile ? String(props.selectedProfile.id) : "");

            return (
              <div key={lensGroupId} className="rounded-box border-base-300 border p-3">
                <div className="flex flex-wrap justify-between gap-3">
                  <div>
                    <div className="text-base-content text-sm font-semibold">
                      Lens group: <span className="font-mono">{lensGroupId}</span>
                    </div>
                    <div
                      className={
                        rowStatus?.status === "in_sync"
                          ? "text-success text-xs"
                          : rowStatus?.status === "out_of_sync"
                            ? "text-warning text-xs"
                            : rowStatus?.status === "missing_profile"
                              ? "text-error text-xs"
                              : "text-base-content/60 text-xs"
                      }
                    >
                      Status: {rowStatus?.status ?? "(unknown)"}
                    </div>
                    {rowStatus?.profile ? (
                      <div className="text-base-content/60 mt-1 text-xs">
                        {props.tr("Profile")}: {rowStatus.profile.name} ·{" "}
                        {props.sourceLabel(rowStatus.profile.source)}
                      </div>
                    ) : null}
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <select
                      value={selectValue}
                      onChange={(event) => {
                        const profileId = event.target.value;
                        if (!profileId) return;
                        props.onApplyProfileToLensGroup(lensGroupId, profileId, !!binding?.locked);
                      }}
                      className="select select-bordered select-sm"
                    >
                      <option value="">(choose profile)</option>
                      {props.profiles
                        .slice()
                        .sort((a, b) => String(a?.name ?? "").localeCompare(String(b?.name ?? "")))
                        .map((profile) => (
                          <option key={String(profile.id)} value={String(profile.id)}>
                            {String(profile.name ?? profile.id)}
                          </option>
                        ))}
                    </select>
                    <button
                      className="btn btn-sm"
                      disabled={!binding?.profile_id}
                      onClick={() => props.onReapplyLensGroupBinding(lensGroupId)}
                    >
                      {props.tr("Reapply")}
                    </button>
                    <label className="label cursor-pointer gap-2">
                      <input
                        type="checkbox"
                        className="checkbox checkbox-sm"
                        checked={!!binding?.locked}
                        onChange={(event) => {
                          if (!binding?.profile_id) return;
                          props.onToggleLensGroupLock(
                            lensGroupId,
                            String(binding.profile_id),
                            event.target.checked,
                          );
                        }}
                      />
                      <span className="label-text text-base-content/70 text-xs">Lock</span>
                    </label>
                  </div>
                </div>
                <div className="text-base-content/60 mt-2 text-xs">
                  Effective fx/fy:{" "}
                  <span className="font-mono">{String(lensGroup?.params?.fx ?? "")}</span> /{" "}
                  <span className="font-mono">{String(lensGroup?.params?.fy ?? "")}</span>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
