import type {
  LensGroupStatusV1,
  LensGroupV1,
  LensProfileBindingV1,
  LensProfileStatusV1,
  LensProfileV1,
} from "../../../app/types";
import type { TrFn } from "./types";

export function lensProfileSourceLabel(
  tr: TrFn,
  source?: string | null
) {
  switch (source) {
    case "manual":
      return tr("Manual");
    case "opencv":
      return tr("OpenCV import");
    case "aura_exchange":
      return tr("Aura Exchange import");
    default:
      return tr("Unknown source");
  }
}

export function sortProfilesByName(profiles: LensProfileV1[]) {
  return profiles
    .slice()
    .sort((a, b) => String(a.name ?? "").localeCompare(String(b.name ?? "")));
}

export function filterProfilesByNameOrId(profiles: LensProfileV1[], filterText: string) {
  const q = filterText.trim().toLowerCase();
  if (!q) return sortProfilesByName(profiles);
  return sortProfilesByName(
    profiles.filter((profile) => {
      const id = String(profile.id ?? "").toLowerCase();
      const name = String(profile.name ?? "").toLowerCase();
      return id.includes(q) || name.includes(q);
    })
  );
}

export function buildLensProfileStatusKey(args: {
  profiles: LensProfileV1[];
  bindings: Record<string, LensProfileBindingV1 | undefined>;
  lensGroups: LensGroupV1[];
}) {
  const profilesKey = JSON.stringify(
    args.profiles.map((profile) => ({
      id: String(profile.id ?? ""),
      name: String(profile.name ?? ""),
      source: profile.source ?? null,
      kind: profile.kind ?? null,
      params: profile.params ?? null,
      locks: profile.locks ?? null,
      priors: profile.priors ?? null,
      rolling_shutter: profile.rolling_shutter ?? null,
      vignetting: profile.vignetting ?? null,
      chromatic_aberration: profile.chromatic_aberration ?? null,
    }))
  );
  const bindingsKey = Object.entries(args.bindings)
    .map(
      ([lensGroupId, binding]) =>
        `${lensGroupId}:${String(binding?.profile_id ?? "")}:${String(binding?.locked ?? "")}:${String(
          binding?.applied_payload_hash ?? ""
        )}`
    )
    .join("|");
  const groupsKey = args.lensGroups.map((group) => String(group.id ?? "")).join("|");
  return `${profilesKey}||${bindingsKey}||${groupsKey}`;
}

export function profileStatusById(statusProfiles: LensProfileStatusV1[]) {
  return new Map(statusProfiles.map((profile) => [profile.id, profile] as const));
}

export function statusByLensGroupId(statusLensGroups: LensGroupStatusV1[]) {
  return new Map(statusLensGroups.map((row) => [row.lens_group_id, row] as const));
}

export function outOfSyncLensGroupIds(statusLensGroups: LensGroupStatusV1[]) {
  return statusLensGroups
    .filter((row) => row.status === "out_of_sync")
    .map((row) => row.lens_group_id);
}
