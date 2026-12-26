import type {
  GroupingConfigV1,
  GroupingManifestGroupV1,
  GroupingManifestV1,
  GroupingPreset,
} from "./types";
export { errorMessage } from "../../../lib/errors";

export function defaultConfig(): GroupingConfigV1 {
  return {
    version: 1,
    mode: "exif_time",
    pano_gap_seconds: 30,
    clock_drift_seconds: 2,
    naive_time_zone: "utc",
    min_images: 2,
    anchor_slot: null,
    filename_prefix_delimiters: "_-",
    bracket_size_override: null,
    bracket_span_seconds: 5,
  };
}

export function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

export function sortedKeys(obj: Record<string, unknown>): string[] {
  return Object.keys(obj).sort((a, b) => a.localeCompare(b));
}

export function normalizeManifest(manifest: GroupingManifestV1): GroupingManifestV1 {
  const out = clone(manifest);
  out.unassigned = (out.unassigned ?? []).slice().sort((a, b) => a.path.localeCompare(b.path));
  out.warnings = (out.warnings ?? []).slice().sort();
  return out;
}

function hashString(value: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < value.length; index += 1) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export function memberPathsForGroup(group: GroupingManifestGroupV1): string[] {
  const members: string[] = [];
  for (const slot of sortedKeys(group.slots)) {
    const slotImages = group.slots[slot] ?? [];
    for (const path of slotImages) {
      if (!members.includes(path)) members.push(path);
    }
  }
  return members;
}

export function reconcileGroupAfterMembershipEdit(group: GroupingManifestGroupV1) {
  const members = memberPathsForGroup(group);
  group.id = `group-${hashString(
    members
      .slice()
      .sort((a, b) => a.localeCompare(b))
      .join("\n"),
  )}`;
  group.capture_time = null;
  const memberSet = new Set(members);
  group.brackets = (group.brackets ?? [])
    .map((bracket) => ({
      ...bracket,
      images: (bracket.images ?? []).filter(
        (image, index, list) => memberSet.has(image) && list.indexOf(image) === index,
      ),
    }))
    .filter((bracket) => bracket.images.length >= 2);
}

export function loadPresets(storageValue: string | null): GroupingPreset[] {
  if (!storageValue) return [];
  try {
    const parsed = JSON.parse(storageValue) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (value): value is GroupingPreset =>
        typeof value === "object" &&
        value !== null &&
        typeof (value as Record<string, unknown>).name === "string" &&
        typeof (value as Record<string, unknown>).config === "object" &&
        (value as Record<string, unknown>).config !== null,
    );
  } catch {
    return [];
  }
}
