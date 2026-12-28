// Answers the browser mock computes for commands that leave the project unchanged.

import type { JobSummary, ProjectStateResponse } from "../app/types";
import { clone } from "./fixtures";
import type { MutableProfileData } from "./types";

/**
 * Deterministic mock per-CP residual: the pair displacement in px, one
 * decimal. Behaves like a real residual for UI purposes (per-CP, stable,
 * changes when the point moves) without a solver in the harness.
 */
export function mockCpErrorPx(point: {
  point_i: [number, number];
  point_j: [number, number];
}): number {
  const dx = point.point_j[0] - point.point_i[0];
  const dy = point.point_j[1] - point.point_i[1];
  return Math.round(Math.hypot(dx, dy) * 10) / 10;
}

export function mockCpList(data: MutableProfileData, imageI?: number, imageJ?: number) {
  const cps = data.state.project.control_points;
  const solutionAvailable = !!data.state.project.camera_solution && !data.state.solution_stale;
  const points = (cps && cps.version === 1 ? cps.points : []).map((point, index) => ({
    index,
    image_i: point.image_i,
    image_j: point.image_j,
    point_i: point.point_i as [number, number],
    point_j: point.point_j as [number, number],
    enabled: point.enabled !== false,
    weight: point.weight ?? 3,
    kind: "normal",
    error_px: solutionAvailable
      ? mockCpErrorPx(point as { point_i: [number, number]; point_j: [number, number] })
      : null,
  }));
  const filtered = points.filter((point) => {
    if (imageI != null && imageJ != null)
      return point.image_i === imageI && point.image_j === imageJ;
    if (imageI != null) return point.image_i === imageI || point.image_j === imageI;
    if (imageJ != null) return point.image_i === imageJ || point.image_j === imageJ;
    return true;
  });
  return { points: filtered, solution_available: solutionAvailable };
}

/**
 * Advance non-terminal jobs by elapsed wall time (browser-mock only): the
 * mock has no job-event stream, so `jobs_list`/`job_get` age running jobs
 * (fresh `started_at`, i.e. started from the UI) to a succeeded end. Boot
 * fixtures carry past timestamps and are left untouched.
 */
export function advanceMockJobs(jobs: JobSummary[], data?: MutableProfileData): JobSummary[] {
  const now = Date.now();
  return jobs.map((job) => {
    if (job.status !== "queued" && job.status !== "running") return job;
    const started = Date.parse(job.started_at ?? "");
    if (!Number.isFinite(started) || now - started > 60_000) return job;
    const progress = Math.min(1, (now - started) / 12_000);
    if (progress >= 1) {
      // An align pass persists a fresh solution on success — the staleness
      // flag clears HERE (completion), matching the backend; clearing at
      // queue time let a canceled align un-stale the project.
      if (data && job.kind === "align_images") {
        data.state = { ...data.state, solution_stale: false };
      }
      return {
        ...job,
        status: "succeeded",
        progress: 1,
        finished_at: new Date(started + 12_000).toISOString(),
        message: "Completed (browser-mock)",
      };
    }
    return { ...job, status: "running", progress, message: "Working (browser-mock)" };
  });
}

export function createSyntheticJob(kind: string, jobs: JobSummary[]): JobSummary {
  return {
    id: `job-${jobs.length + 1}`,
    kind,
    status: "queued",
    progress: 0,
    started_at: new Date().toISOString(),
    finished_at: null,
    message: "Queued from profile harness",
  };
}

function createMetadataSummary(overrides: Record<string, unknown> = {}) {
  return {
    format: "jpeg",
    image_width: 8192,
    image_height: 4096,
    photosphere_equirect: true,
    gps: null,
    heading_deg: 0,
    pitch_deg: 0,
    roll_deg: 0,
    ...overrides,
  };
}

export function createMetadataFixPreview(path: string, args: Record<string, unknown>) {
  return {
    current: createMetadataSummary(),
    target: createMetadataSummary({
      gps:
        args.lat_deg !== null &&
        args.lat_deg !== undefined &&
        args.lon_deg !== null &&
        args.lon_deg !== undefined
          ? {
              lat_deg: Number(args.lat_deg),
              lon_deg: Number(args.lon_deg),
              alt_m: args.alt_m == null ? null : Number(args.alt_m),
            }
          : null,
      heading_deg: args.heading_deg == null ? 0 : Number(args.heading_deg),
      pitch_deg: args.pitch_deg == null ? 0 : Number(args.pitch_deg),
      roll_deg: args.roll_deg == null ? 0 : Number(args.roll_deg),
    }),
    backup_path: `${path || "/profile/out/pano-final.jpg"}.bak`,
  };
}

export function createHelpPage(docPath: string) {
  const title = (
    docPath
      .split("/")
      .pop()
      ?.replace(/\.[^.]+$/, "")
      .replace(/[-_]/g, " ") ?? "Help"
  )
    .split(" ")
    .map((word) => (word ? word.charAt(0).toUpperCase() + word.slice(1) : word))
    .join(" ");
  return {
    doc_path: docPath,
    markdown: `# ${title}\n\nThe full guide for this workspace lives in \`${docPath}\`.`,
    resolved_path: `/Users/alex/code/aurastitch/${docPath}`,
    online_url: null,
  };
}

export function createOpenPathPlan(paths: string[]) {
  const plan = {
    project_paths: [] as string[],
    viewer_paths: [] as string[],
    batch_lists: [] as Array<{ path: string }>,
    image_paths: [] as string[],
    unsupported_paths: [] as string[],
    errors: [] as string[],
  };

  for (const path of paths) {
    if (path.endsWith(".batch.json")) {
      plan.batch_lists.push({ path });
    } else if (path.endsWith(".aurastitch.json")) {
      plan.project_paths.push(path);
    } else if (/\.(jpg|jpeg|png|tif|tiff|dng)$/i.test(path)) {
      plan.image_paths.push(path);
    } else {
      plan.unsupported_paths.push(path);
    }
  }

  return plan;
}

export function createControlPointAssistantReport(state: ProjectStateResponse) {
  const enabledImages = state.project.images.filter((image) => image.enabled);
  const [first, second] = enabledImages;
  return {
    version: 1,
    total_pairs_considered: Math.max(enabledImages.length - 1, 1),
    missing_pairs_cap: state.project.control_point_assistant?.missing_pairs_cap ?? 200,
    missing_pairs:
      first && second
        ? [
            {
              image_i: first.id,
              image_j: second.id,
              hint: "low_overlap",
              reason:
                "Profile harness synthetic report: overlap confidence is low in the top-left sector.",
              num_keypoints_i: 482,
              num_keypoints_j: 501,
              num_raw_matches: 96,
              num_inliers: 41,
              inlier_ratio: 0.43,
              mean_residual_px: 1.38,
            },
          ]
        : [],
  };
}

export function createResponseCurveEstimate(state: ProjectStateResponse, bracketId: string) {
  const imageIds = state.project.images
    .filter((image) => (image.bracket_id ?? "").trim() === bracketId)
    .map((image) => image.id)
    .slice(0, 3);
  return {
    bracket_id: bracketId,
    image_ids: imageIds,
    estimate: {
      asset: {
        version: 1,
        id: `curve-${bracketId || "profile"}`,
        name: `Estimated ${bracketId || "Bracket"} curve`,
        camera_model_key: "sony-ilce-7rm5",
        channels: {
          channels: "mono",
          samples: [0, 0.04, 0.1, 0.18, 0.32, 0.5, 0.68, 0.84, 1],
        },
        provenance: {
          source_kind: "estimated_bracket_set",
          source_label: bracketId || "Profile harness",
          tool_version: "browser-mock",
          content_hash: "profile-curve-hash",
        },
      },
      metrics: {
        coverage: 0.92,
        residual_mean: 0.018,
        residual_p95: 0.051,
        sample_count: 64,
        warnings: [],
      },
    },
  };
}

export function createLensDbAutoMatchResponse() {
  return {
    global_db_path: "/profile/config/lens-db.json",
    query_count: 1,
    mixed_queries: false,
    outcome: {
      status: "matched",
      candidate: {
        entry_stable_id: "sony-fe-24-70-f28-gm2",
        variant_stable_id: "24mm-default",
        entry_payload_hash: "entry-profile-hash",
        variant_payload_hash: "variant-profile-hash",
        query: {
          camera_make: "Sony",
          camera_model: "ILCE-7RM5",
          lens_model: "FE 24-70mm F2.8 GM II",
          focal_length_mm: 24,
          orientation: 1,
        },
        score: {
          total_score: 0.97,
          camera_score: 1,
          lens_score: 1,
          focal_length_score: 0.96,
          orientation_score: 1,
          focus_score: 0.9,
          focal_length_delta_mm: 0.1,
          reasons: ["Exact camera match", "Exact lens match", "Focal length within tolerance"],
        },
      },
      alternatives: [],
    },
  };
}

export function createBatchBuilderPlan(
  inputDir: string,
  pattern: string,
  recursive: boolean,
  config: Record<string, unknown>,
) {
  const first = `${inputDir || "/profile/import"}/capture-001.dng`;
  const second = `${inputDir || "/profile/import"}/capture-002.dng`;
  const third = `${inputDir || "/profile/import"}/capture-003.dng`;
  const fourth = `${inputDir || "/profile/import"}/capture-004.dng`;
  return {
    input_dir: inputDir || "/profile/import",
    pattern: pattern || "*.jpg",
    recursive,
    manifest: {
      version: 1,
      config: clone(config),
      groups: [
        {
          id: "group-a",
          name: "Morning capture",
          capture_time: "2026-03-22T08:10:00Z",
          slots: {
            left: [first],
            right: [second],
          },
          brackets: [{ id: "bracket-a", images: [first, second] }],
        },
        {
          id: "group-b",
          name: "Courtyard capture",
          capture_time: "2026-03-22T08:22:00Z",
          slots: {
            left: [third],
            right: [fourth],
          },
          brackets: [{ id: "bracket-b", images: [third, fourth] }],
        },
      ],
      unassigned: [],
      warnings: [],
    },
    diagnostics: {
      version: 1,
      events: [
        {
          kind: "info",
          group_id: "group-a",
          message: "Profile harness grouped images by timestamp.",
        },
      ],
    },
    jobs: [
      {
        group_id: "group-a",
        name_hint: "Morning capture",
        inputs_abs: [first, second],
        bracket_ids_by_rel: {
          "capture-001.dng": "bracket-a",
          "capture-002.dng": "bracket-a",
        },
      },
      {
        group_id: "group-b",
        name_hint: "Courtyard capture",
        inputs_abs: [third, fourth],
        bracket_ids_by_rel: {
          "capture-003.dng": "bracket-b",
          "capture-004.dng": "bracket-b",
        },
      },
    ],
  };
}
