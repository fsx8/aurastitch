import { describe, expect, it } from "vite-plus/test";
import { buildLensProfilesViewState } from "./viewState";

describe("lens profiles view state", () => {
  it("derives filtered and selected profiles from project state", () => {
    const viewState = buildLensProfilesViewState({
      project: {
        lens_profiles: [
          { id: "profile-b", name: "Beta" },
          { id: "profile-a", name: "Alpha" },
        ],
        lens_groups: [{ id: "group-1" }, { id: "group-2" }],
        lens_profile_bindings: {
          "group-1": { profile_id: "profile-a", locked: false },
        },
      } as any,
      status: null,
      filter: "alp",
      selectedId: "profile-a",
    });

    expect(viewState.filteredProfiles.map((profile) => profile.id)).toEqual(["profile-a"]);
    expect(viewState.sortedProfiles.map((profile) => profile.id)).toEqual([
      "profile-a",
      "profile-b",
    ]);
    expect(viewState.selectedProfile?.id).toBe("profile-a");
    expect(viewState.availableLensGroupIds).toEqual(["group-1", "group-2"]);
  });

  it("derives status maps and out-of-sync bindings", () => {
    const viewState = buildLensProfilesViewState({
      project: {
        lens_profiles: [{ id: "profile-a", name: "Alpha" }],
        lens_groups: [{ id: "group-1" }],
        lens_profile_bindings: {
          "group-1": { profile_id: "profile-a", locked: true },
        },
      } as any,
      status: {
        profiles: [{ id: "profile-a", source: "manual", bindings_count: 1 }],
        lens_groups: [
          {
            lens_group_id: "group-1",
            status: "out_of_sync",
            profile_id: "profile-a",
            source: "manual",
          },
        ],
      } as any,
      filter: "",
      selectedId: "profile-a",
    });

    expect(viewState.statusProfileByIdMap.get("profile-a")?.bindings_count).toBe(1);
    expect(viewState.statusByLensGroupIdMap.get("group-1")?.status).toBe("out_of_sync");
    expect(viewState.outOfSyncLensGroupIdList).toEqual(["group-1"]);
  });
});
