import type {
  PanobellaProjectV1,
  LensProfileBindingV1,
  LensProfilesStatusResponse,
  LensProfileStatusV1,
  LensGroupStatusV1,
} from "../../../app/types";
import {
  buildLensProfileStatusKey,
  filterProfilesByNameOrId,
  outOfSyncLensGroupIds,
  profileStatusById,
  sortProfilesByName,
  statusByLensGroupId,
} from "./lensProfilesUtils";

const EMPTY_LENS_PROFILE_BINDINGS: Record<string, LensProfileBindingV1 | undefined> = {};
const EMPTY_LENS_PROFILE_STATUS: LensProfileStatusV1[] = [];
const EMPTY_LENS_GROUP_STATUS: LensGroupStatusV1[] = [];

export function buildLensProfilesViewState(options: {
  project: PanobellaProjectV1;
  status: LensProfilesStatusResponse | null;
  filter: string;
  selectedId: string | null;
}) {
  const profiles = options.project.lens_profiles ?? [];
  const lensGroups = options.project.lens_groups ?? [];
  const bindings = options.project.lens_profile_bindings ?? EMPTY_LENS_PROFILE_BINDINGS;
  const filteredProfiles = filterProfilesByNameOrId(profiles, options.filter);
  const sortedProfiles = sortProfilesByName(profiles);
  const selectedProfile = options.selectedId
    ? (profiles.find((profile) => String(profile.id) === options.selectedId) ?? null)
    : null;
  const statusProfiles = options.status?.profiles ?? EMPTY_LENS_PROFILE_STATUS;
  const statusLensGroups = options.status?.lens_groups ?? EMPTY_LENS_GROUP_STATUS;

  return {
    profiles,
    lensGroups,
    bindings,
    filteredProfiles,
    sortedProfiles,
    selectedProfile,
    statusKey: buildLensProfileStatusKey({ profiles, bindings, lensGroups }),
    statusProfileByIdMap: profileStatusById(statusProfiles),
    statusByLensGroupIdMap: statusByLensGroupId(statusLensGroups),
    outOfSyncLensGroupIdList: outOfSyncLensGroupIds(statusLensGroups),
    availableLensGroupIds: lensGroups
      .map((group) => String(group.id ?? ""))
      .filter((lensGroupId) => lensGroupId.length > 0),
  };
}
