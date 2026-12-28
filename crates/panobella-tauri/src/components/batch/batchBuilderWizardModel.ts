/**
 * Pure logic for the Batch Builder wizard (2-step layout):
 * the editable groups table and the deterministic ordering helpers the
 * wizard feeds into `batch_builder_detect_groups` /
 * `batch_builder_generate_projects`. No IPC and no React here — kept
 * separately testable (deterministic ordering is a repo rule).
 */

export type WizardGroup = {
  /** Seeds the generated project/output directory name (sanitized backend-side). */
  name: string;
  /** Absolute image paths in the user's chosen order. */
  images: string[];
};

/**
 * Step-1 detection mode. `fixed_count` is the default (historical behavior);
 * `content` is "detect panoramas by content": EXIF-time cadence
 * clustering that splits when the inter-shot gap exceeds
 * `content_gap_multiple ×` the median interval.
 */
export const DETECTION_MODES = ["fixed_count", "content"] as const;
export type DetectionMode = (typeof DETECTION_MODES)[number];

export type DetectGroupsRequest = {
  input_dir: string;
  pattern: string;
  recursive: boolean;
  fixed_count: number;
  min_images: number;
  mode: DetectionMode;
  content_gap_multiple: number;
};

export type DetectGroupsResponse = {
  input_dir: string;
  pattern: string;
  recursive: boolean;
  mode: string;
  fixed_count: number;
  min_images: number;
  content_gap_multiple: number;
  groups: WizardGroup[];
  unassigned: { path: string; reason: string }[];
  warnings: string[];
};

export type GenerateOptions = {
  run_align_before: boolean;
  delete_project_after: boolean;
  /** Generate from the built-in settings-only empty template (no file). */
  use_empty_template: boolean;
};

export type GenerateRequest = {
  groups: WizardGroup[];
  template_path: string;
  out_dir: string;
  state_path: string;
  options: GenerateOptions;
};

export type GeneratedProject = {
  name: string;
  project_path: string;
  output_dir: string;
  inputs: number;
};

export type GenerateResponse = {
  version: number;
  state_path: string;
  output_dir: string;
  jobs: GeneratedProject[];
  summary_path: string;
};

export const DEFAULT_PATTERN = "*.jpg";
export const DEFAULT_FIXED_COUNT = 2;
export const DEFAULT_MIN_IMAGES = 2;
export const DEFAULT_CONTENT_GAP_MULTIPLE = 3;

/**
 * Sentinel template value for the wizard's "Empty template" option: step 2
 * generates from `TemplateV1::empty_default()` (project settings only, no
 * images or control points) and the generated jobs carry no template ref.
 * The sentinel never reaches the backend — the request maps it to
 * `use_empty_template: true` with an empty `template_path`.
 */
export const EMPTY_TEMPLATE_PATH = "__empty_template__";

export function isEmptyTemplatePath(path: string): boolean {
  return path === EMPTY_TEMPLATE_PATH;
}

/** Filename stem used as the default group name for manual picks. */
export function fileStem(path: string): string {
  const base = path.replace(/\\/g, "/").split("/").pop() ?? path;
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(0, dot) : base;
}

/** Deterministic unique group name: `base`, `base-2`, `base-3`, ... */
export function uniqueGroupName(base: string, existing: WizardGroup[]): string {
  const taken = new Set(existing.map((g) => g.name));
  if (!taken.has(base)) return base;
  for (let n = 2; ; n += 1) {
    const candidate = `${base}-${n}`;
    if (!taken.has(candidate)) return candidate;
  }
}

/** Manual image selection: one new group per pick set, sorted for determinism. */
export function groupFromManualSelection(
  picked: string[],
  existing: WizardGroup[],
): { groups: WizardGroup[]; addedGroup: WizardGroup } {
  const sorted = sortPaths(picked);
  const base = sorted.length > 0 ? fileStem(sorted[0]) : "group";
  const addedGroup: WizardGroup = {
    name: uniqueGroupName(base, existing),
    images: sorted,
  };
  return { groups: [...existing, addedGroup], addedGroup };
}

/** Repo rule: deterministic ordering — sorted paths, stable dedup. */
export function sortPaths(paths: string[]): string[] {
  return [...paths].sort().filter((p, i, arr) => i === 0 || arr[i - 1] !== p);
}

export function removeGroup(groups: WizardGroup[], index: number): WizardGroup[] {
  return groups.filter((_, i) => i !== index);
}

export function moveGroup(groups: WizardGroup[], from: number, to: number): WizardGroup[] {
  if (from === to || from < 0 || to < 0 || from >= groups.length || to >= groups.length) {
    return groups;
  }
  const next = [...groups];
  const [moved] = next.splice(from, 1);
  next.splice(to, 0, moved);
  return next;
}

export function removeImage(
  groups: WizardGroup[],
  groupIndex: number,
  imageIndex: number,
): WizardGroup[] {
  return groups
    .map((group, i) =>
      i === groupIndex
        ? { ...group, images: group.images.filter((_, j) => j !== imageIndex) }
        : group,
    )
    .filter((group) => group.images.length > 0);
}

export function moveImage(
  groups: WizardGroup[],
  groupIndex: number,
  from: number,
  to: number,
): WizardGroup[] {
  return groups.map((group, i) => {
    if (i !== groupIndex) return group;
    if (
      from === to ||
      from < 0 ||
      to < 0 ||
      from >= group.images.length ||
      to >= group.images.length
    ) {
      return group;
    }
    const images = [...group.images];
    const [moved] = images.splice(from, 1);
    images.splice(to, 0, moved);
    return { ...group, images };
  });
}

export function renameGroup(groups: WizardGroup[], index: number, name: string): WizardGroup[] {
  return groups.map((group, i) => (i === index ? { ...group, name } : group));
}

/** Recent templates memory for the Use-template dropdown (localStorage-backed). */
export function loadRecentTemplates(raw: string | null): string[] {
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((p): p is string => typeof p === "string").slice(0, 5);
  } catch {
    return [];
  }
}

/** Dedup + cap; the caller owns localStorage serialization. */
export function persistRecentTemplates(paths: string[]): string[] {
  return paths.filter((p, i, arr) => arr.indexOf(p) === i).slice(0, 5);
}
