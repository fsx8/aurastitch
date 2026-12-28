import type { LensProfileStatusV1, LensProfileV1 } from "../../../app/types";
import type { TrFn } from "./types";

type LensProfilesLibrarySectionProps = {
  tr: TrFn;
  profilesCount: number;
  filter: string;
  onFilterChange: (value: string) => void;
  filteredProfiles: LensProfileV1[];
  selectedProfileId: string | null;
  onSelectProfile: (id: string) => void;
  statusProfileById: Map<string, LensProfileStatusV1>;
  sourceLabel: (source?: string | null) => string;
  onCreateFromLensGroup: () => void;
  onImportOpenCv: () => void;
  onImportPanobellaExchange: () => void;
  onRemoveSelected: () => void;
  canRemoveSelected: boolean;
};

export function LensProfilesLibrarySection(props: LensProfilesLibrarySectionProps) {
  return (
    <section className="rounded-box border-base-300 bg-base-100 border p-4 shadow-sm">
      <div className="mb-3 flex items-center justify-between gap-2">
        <div className="text-base-content font-semibold">Project Profiles</div>
        <div className="badge badge-ghost badge-sm">{props.profilesCount}</div>
      </div>
      <div className="text-base-content/60 mb-3 text-xs">
        Imports, rename, apply, and delete actions affect this project only.
      </div>
      <input
        value={props.filter}
        onChange={(event) => props.onFilterChange(event.target.value)}
        placeholder="Filter by name/id"
        className="input input-bordered w-full"
      />
      <div className="mt-3 flex max-h-[22.5rem] flex-col gap-2 overflow-auto">
        {props.filteredProfiles.map((profile) => {
          const profileId = String(profile.id);
          return (
            <button
              key={profileId}
              onClick={() => props.onSelectProfile(profileId)}
              className={
                props.selectedProfileId === profileId
                  ? "rounded-box border-primary/30 bg-primary/10 border p-3 text-left"
                  : "rounded-box border-base-300 bg-base-100 border p-3 text-left"
              }
            >
              <div className="text-base-content text-sm font-semibold">
                {String(profile.name ?? profile.id)}
              </div>
              <div className="text-base-content/60 font-mono text-xs">{profileId}</div>
              <div className="mt-2 flex flex-wrap gap-1.5">
                <span className="badge badge-info badge-outline badge-sm">
                  {props.sourceLabel(props.statusProfileById.get(profileId)?.source ?? null)}
                </span>
                <span className="badge badge-ghost badge-sm">
                  {props.statusProfileById.get(profileId)?.kind ?? String(profile.kind ?? "")}
                </span>
                <span className="badge badge-warning badge-outline badge-sm">
                  {props.tr("Project scope")}
                </span>
              </div>
            </button>
          );
        })}
        {props.filteredProfiles.length === 0 && (
          <div className="text-base-content/50 text-sm">(no matches)</div>
        )}
      </div>
      <div className="mt-3 flex flex-wrap gap-2">
        <button onClick={props.onCreateFromLensGroup} className="btn btn-sm">
          New from lens group
        </button>
        <button className="btn btn-sm" onClick={props.onImportOpenCv}>
          Import OpenCV
        </button>
        <button className="btn btn-sm" onClick={props.onImportPanobellaExchange}>
          Import Panobella Exchange
        </button>
        <button
          className="btn btn-sm btn-error"
          disabled={!props.canRemoveSelected}
          onClick={props.onRemoveSelected}
        >
          Remove
        </button>
      </div>
    </section>
  );
}
