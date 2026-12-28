// Constant data and the initial state of the browser mock, including the GL parity fixture.

import type {
  JobDetail,
  JobSummary,
  LaunchContextResponse,
  ProjectStateResponse,
} from "../app/types";
import type { ControlPointV1 } from "../app/types/project";
import type { UiModeTabId } from "../uiMode";
import { normalizeUiTabId } from "../uiMode";
import { rotationMatrixFromYawPitchRollDeg } from "../workbench/math/euler";
import type { BatchListDetail, BatchListJob, MutableProfileData } from "./types";

export const PROFILE_PROJECT_PATH = "/profile/large-project.aurastitch.json";
export const PROFILE_BATCH_PATH = "/profile/large-project.batch.json";
// 512x256 synthetic panorama stand-in: a real intrinsic size so the editor
// canvas renders at its natural aspect under width:auto sizing.
export const PROFILE_PREVIEW_PNG_BASE64 =
  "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";
export const PROFILE_JOB_RESULT = {
  output_path: "/profile/out/pano-final.jpg",
  run_report_json: JSON.stringify(
    {
      gpu: {
        warp_sampling: {
          used: true,
          selected_device_name: "Apple M3 Max",
          selected_backend: "Metal",
          selected_device_id: "metal:apple-m3-max",
          fallback_reason: null,
        },
      },
      timings_ms: {
        stages: {
          decode: 421,
          align: 884,
          optimize: 1692,
          blend: 2420,
          post_process: 331,
        },
      },
      post_process: {
        hdr_workflow: "merge_to_hdr",
        hdr_exposure_ev: 0.35,
        tone_curve_strength: 0.48,
        saturation: 1.06,
      },
      plugin_runs: [
        {
          kind: "cpgen",
          plugin_id: "cpgen:external-json-v1",
          deterministic: true,
          input_digest_sha256: "7a3183",
          output_digest_sha256: "9d11f7",
        },
      ],
    },
    null,
    2,
  ),
};
export const DEFAULT_LAUNCH_CONTEXT: LaunchContextResponse = {
  kind: "none",
  path: null,
  message: null,
  restored_session: false,
};
export const DEFAULT_MONITOR_STATUS = {
  current_monitor: null,
  available_monitors: [],
  mode: "off",
  resolved_source: "browser-mock",
  resolved_profile_path: null,
  resolved_profile_description: null,
  applied: false,
  warnings: [],
} as const;
export const DEFAULT_GPU_DEVICES = [
  {
    id: "metal:apple-m3-max",
    name: "Apple M3 Max",
    backend: "Metal",
    device_type: "IntegratedGpu",
    vendor: 0,
    device: 0,
  },
];

export function clone<T>(value: T): T {
  return structuredClone(value);
}

export function inferMockOsName(): "linux" | "macos" | "windows" {
  const platform = navigator.userAgent.toLowerCase();
  if (platform.includes("mac")) return "macos";
  if (platform.includes("win")) return "windows";
  return "linux";
}

export function normalizeTab(value: string | null): UiModeTabId {
  if (!value) return "source_images";
  return normalizeUiTabId(value);
}

/**
 * GL-parity fixture payload (`?fixture=gl-parity`).
 *
 * `e2e/pe-gl-parity.spec.ts` installs `window.__GL_PARITY_FIXTURE__` via
 * Playwright's `addInitScript` before the app boots; the mock then serves the
 * generated fixture project (`crates/aurastitch-tauri/e2e/__fixtures__/
 * gl-parity/`) instead of its synthetic one. Requires BOTH the URL param and
 * the global — the default mock behavior is untouched otherwise.
 */
type GlParityFixtureGlobal = {
  caseName: string;
  /** Serialized `AuraProjectV1` from the `pe_frame_fixtures` generator. */
  project: Record<string, unknown>;
  /** Real source PNGs (base64) with their true pixel size. */
  images: Array<{ id: number; pngBase64: string; width: number; height: number }>;
  /** Engine-solved per-image gains keyed by image id (RenderExtras shape). */
  gains: Record<string, [number, number, number]>;
};

declare global {
  interface Window {
    __GL_PARITY_FIXTURE__?: GlParityFixtureGlobal;
  }
}

export function readGlParityFixture(searchParams: URLSearchParams): GlParityFixtureGlobal | null {
  if (searchParams.get("fixture") !== "gl-parity") return null;
  const fixture = window.__GL_PARITY_FIXTURE__;
  if (!fixture || !Array.isArray(fixture.images) || !fixture.project) {
    throw new Error(
      "gl-parity fixture requested (?fixture=gl-parity) but window.__GL_PARITY_FIXTURE__ is missing — open the page through e2e/pe-gl-parity.spec.ts",
    );
  }
  return fixture;
}

function createLargeProjectState(): ProjectStateResponse {
  const images = Array.from({ length: 180 }, (_, index) => {
    const id = index;
    const lensGroupId = `lens-group-${index % 12}`;
    const selectedPreset = index % 3 === 0 ? "xmp" : index % 3 === 1 ? "database" : "exif";
    return {
      id,
      image: { path: `/profile/images/capture-${String(index + 1).padStart(3, "0")}.dng` },
      enabled: index % 17 !== 0,
      lens_group_id: lensGroupId,
      exposure_group_id: `exp-${index % 10}`,
      wb_group_id: `wb-${index % 6}`,
      wb_kelvin_offset: index % 9 === 0 ? 180 : 0,
      wb_tint_offset: index % 7 === 0 ? 0.22 : 0,
      exposure_value: index % 4 === 0 ? 0.2 : index % 4 === 2 ? -0.2 : 0,
      exposure_gain_rgb: index % 11 === 0 ? [1.25, 1.25, 1.25] : null,
      viewpoint_correction: index % 13 === 0,
      camera_metadata_override:
        index % 23 === 0
          ? {
              camera_make: "ProfileCam",
              camera_model: `Override ${index % 5}`,
              lens_name: "Profile Prime",
              sensor_width_mm: 44,
              sensor_height_mm: 33,
            }
          : null,
      exif: {
        make_name: "Sony",
        model_name: id % 2 === 0 ? "ILCE-7RM5" : "ILCE-7CR",
        lens_model: id % 4 === 0 ? "FE 24-70mm F2.8 GM II" : "FE 16-35mm F4 PZ",
        sensor_width_mm: 35.7,
        sensor_height_mm: 23.8,
        focal_length_mm: id % 4 === 0 ? 24 : 35,
        focal_length_35mm: id % 4 === 0 ? 24.3 : 34.8,
        exposure_time: id % 3 === 0 ? 0.005 : 0.004,
        f_number: 10,
        iso: 100,
        orientation: 1,
        capture_time: `2026-03-22T${String(Math.floor(index / 10) % 24).padStart(2, "0")}:${String((index * 3) % 60).padStart(2, "0")}:00Z`,
        provenance: {
          make_name: "database",
          model_name: selectedPreset,
          lens_model: "exif",
          sensor_width_mm: "database",
          focal_length_mm: "exif",
          capture_time: selectedPreset,
          orientation: "exif",
        },
        matched_camera_sensor_db:
          index % 5 === 0
            ? {
                stable_id: id % 2 === 0 ? "sony-ilce-7rm5" : "sony-ilce-7cr",
                payload_hash: `hash-${index}`,
              }
            : null,
        issues:
          index % 29 === 0
            ? [
                {
                  path: `/profile/images/capture-${String(index + 1).padStart(3, "0")}.dng`,
                  field: "capture_time",
                  source: "xmp",
                  message: `capture-${String(index + 1).padStart(3, "0")}.dng: malformed capture_time`,
                },
              ]
            : [],
      },
      source_metadata: {
        make_name: "Sony Corporation",
        model_name: id % 2 === 0 ? "ILCE-7RM5" : "ILCE-7CR",
        lens_model: id % 4 === 0 ? "FE 24-70mm F2.8 GM II" : "FE 16-35mm F4 PZ",
        sensor_width_mm: null,
        sensor_height_mm: null,
        focal_length_mm: id % 4 === 0 ? 24 : 35,
        focal_length_35mm: id % 4 === 0 ? 24 : 35,
        orientation: 1,
        capture_time: `2026-03-22T${String(Math.floor(index / 10) % 24).padStart(2, "0")}:${String((index * 3) % 60).padStart(2, "0")}:00Z`,
      },
    };
  });

  return {
    project_path: PROFILE_PROJECT_PATH,
    autosave_path: "/profile/autosave/large-project.aurastitch.autosave.json",
    recovery_available: true,
    dirty: false,
    undo: { can_undo: true, can_redo: false, undo_len: 8, redo_len: 0 },
    editor_preview_mode: "display_referred",
    project: {
      version: 1,
      images,
      camera_solution: {
        version: 1,
        // Solved-pose stand-ins covering every image (yaw rings 10 shots).
        poses: Object.fromEntries(
          images.map((img, index) => [
            String(img.id),
            {
              rotation: rotationMatrixFromYawPitchRollDeg(
                ((index % 10) - 4.5) * 30,
                ((index % 3) - 1) * 1.5,
                ((index % 5) - 2) * 0.4,
              ),
              focal_length_px: 1810,
              lens: null,
              ca: null,
              translation: null,
            },
          ]),
        ),
        inputs_hash: "browser-mock-solution-hash",
        mean_reprojection_error_px: 0.82,
        solver: "browser-mock:orb_rust",
      },
      response_curves: [
        {
          version: 1,
          id: "curve-estimated-sony",
          name: "Sony A7 (estimated)",
          camera_model_key: null,
          channels: { channels: "mono", samples: [0, 0.25, 0.5, 0.75, 1] },
          provenance: { source_kind: "manual", tool_version: "browser-mock", content_hash: "mock" },
        },
      ],
      image_response_curves: {
        "1": { explicit: { asset_id: "curve-estimated-sony" } },
      },
      lens_groups: Array.from({ length: 12 }, (_, index) => ({
        id: `lens-group-${index}`,
        label: `Lens ${index + 1}`,
      })),
      lens_group_camera_overrides: {
        "lens-group-2": {
          camera_make: "Sony",
          camera_model: "ILCE-7RM5",
          lens_name: "FE 24-70mm F2.8 GM II",
          sensor_width_mm: 35.7,
          sensor_height_mm: 23.8,
        },
      },
      lens_db_decisions: {
        "lens-group-2": {
          status: "matched",
          candidate: {
            entry_stable_id: "sony-fe-24-70-f28-gm2",
            variant_stable_id: "default",
            entry_payload_hash: "mock-entry-hash",
            variant_payload_hash: "mock-variant-hash",
            score: {
              total_score: 0.94,
              camera_score: 1,
              lens_score: 0.9,
              focal_length_score: 0.92,
              orientation_score: 1,
              focus_score: 1,
              focal_length_delta_mm: 0,
              reasons: ["camera make/model match"],
            },
            query: {
              camera_make: "Sony",
              camera_model: "ILCE-7RM5",
              lens_model: "FE 24-70mm F2.8 GM II",
              focal_length_mm: 24,
              orientation: 1,
              focus_distance_m: null,
            },
          },
          alternatives: [],
        },
      },
      control_point_assistant: {
        exclude_from_mask_red: true,
        mask_red_threshold: 144,
        exclusion_rects: {
          4: [{ x: 0.12, y: 0.18, w: 0.2, h: 0.14 }],
        },
        missing_pairs_cap: 200,
        sensitivity_preset: "high_detail",
        generator_plugin: "cpgen:external-json-v1",
      },
      control_points: createMockControlPoints(),
      rig: {
        version: 1,
        name: "stereo",
        slots: [
          {
            id: "left",
            label: "Left",
            rotation_rig_from_cam: [
              [1, 0, 0],
              [0, 1, 0],
              [0, 0, 1],
            ],
            translation_rig: null,
            lock_rotation: true,
            lock_translation: true,
          },
          {
            id: "right",
            label: "Right",
            rotation_rig_from_cam: [
              [1, 0, 0],
              [0, 1, 0],
              [0, 0, 1],
            ],
            translation_rig: null,
            lock_rotation: true,
            lock_translation: true,
          },
        ],
        instances: [{ id: "capture0", slots: { left: 0, right: 1 } }],
      },
      stereo: null,
      metadata: {
        gps: { lat_deg: 41.3874, lon_deg: 2.1686, alt_m: 18 },
        heading_deg: 128,
        pitch_deg: -1.2,
        roll_deg: 0.8,
      },
      metadata_placement: {
        enabled: true,
        already_positioned_mode: "auto",
        detected_already_positioned: true,
        detection_reason:
          "Detected already-positioned capture set from 148 metadata-tagged images.",
        images: Object.fromEntries(
          images
            .filter((image) => image.id % 8 === 0)
            .map((image) => [
              image.id,
              {
                enabled: image.id % 16 !== 0,
                prior: {
                  image_idx: image.id,
                  yaw_deg: image.id * 2.4,
                  pitch_deg: -4 + (image.id % 5),
                  roll_deg: (image.id % 7) - 3,
                  confidence: 0.72,
                  source_kind: "drone",
                  tags_used: ["drone-dji:GimbalYawDegree", "drone-dji:GimbalPitchDegree"],
                },
                warning:
                  image.id % 24 === 0 ? "Metadata angle span is narrower than expected." : null,
              },
            ]),
        ),
      },
      photometric: {
        exposure_comp: "on",
        exposure_mode: "scalar",
        exposure_reference_id: 4,
        hdr_workflow: "merge_to_hdr",
        wb_kelvin: 6400,
        wb_tint: 3,
        tonemap: { exposure: 0.25, contrast: 1.08, saturation: 1.03, gamma: 2.2 },
        raw_preprocess: { noise_reduction: true, ca_removal: true },
        // Schema-real values ("off"|"on" + the optimum mode id): the PE Seam
        // tool's guard reads these, so the mock exercises the real path.
        seam: "off",
        seam_mode: "graphcut",
        seam_priority_weight: 1.2,
        seam_smoothness_weight: 0.88,
        seam_levels: 4,
        mask_behavior: "transparent",
        vignetting_strength: 0.94,
        blend: "feather",
        multiband_levels: null,
        zero_overlap: false,
      },
      optimize: {
        lens_grouping: "auto_focal_length",
        focal_bin_mm: 5,
        optimize_poses: true,
        fixed_images: [],
        optimize_lens: true,
        optimize_distortion: true,
        optimize_principal_point: false,
        optimize_shift: false,
        optimize_viewpoint: true,
        viewpoint_plane_axis: "z",
        robust_loss: "huber",
        self_calib: "off",
        self_calib_iters: 0,
        optimize_rolling_shutter: false,
        rolling_shutter_default: null,
        vignetting: "per_lens_group",
        vignetting_terms: 3,
        vignetting_lambda: 0.1,
        ca: "off",
        ca_model: "brown-conrady",
      },
      editor: {
        global_yaw_deg: 0,
        global_pitch_deg: 0,
        global_roll_deg: 0,
        projection: "spherical",
        projection_settings: {
          equirectangular_compression: 0,
          cylindrical_compression: 0,
          mercator_compression: 0,
          vedutismo_compression: 0,
        },
        crop_rect: null,
        output_width: 8192,
        output_height: 4096,
        rectilinear_hfov_deg: 90,
      },
      editor_ui: {
        overlays: {
          grid_enabled: true,
          grid_density: 4,
          horizon_enabled: false,
          seam_overlay_enabled: false,
          seam_overlay_mode: "cost",
          mask_overlay_enabled: false,
          exposure_overlay_enabled: false,
          exposure_overlay_mode: "gain",
          ghost_overlay_enabled: false,
          cost_overlay_enabled: false,
        },
        detail_viewer: {
          mode: "zoom",
          zoom: 4,
          source_image_id: null,
        },
        annotations: {
          version: 1,
          layers: [],
        },
      },
      color_management: {
        enabled: false,
        ocio_config: null,
        display: "sRGB",
        view: "Unmanaged",
      },
      output: {
        format: "png",
        ldr_profile: "srgb",
        hdr_profile: "rec2100-hlg",
        colorspace: "srgb",
        input_assume: "srgb",
        stereo_layout: "separate",
      },
      parallax: {
        mode: "off",
        planes: [],
        depth_hints: { enabled: false },
        seam: {},
      },
      patches: [],
      lens_profiles: [],
      stitch_mode: "panorama",
      planar: { transform_model: "homography", reference_image_id: null },
      lens_group_response_curves: {},
      straighten_constraints: [],
    },
    recent_projects: [
      "/profile/projects/mallorca-dawn.aurastitch.json",
      "/profile/projects/studio-turntable.aurastitch.json",
    ],
    recent_files: [],
    session_restore_enabled: true,
    solution_stale: false,
    preferences_sources: {},
    managed_defaults_path: null,
    managed_defaults_warnings: [],
    preferences: {
      version: 1,
      language: "en",
      ui_mode: "advanced",
      picture_window: false,
      theme: null,
      accent: null,
      warning_acknowledgements: {},
      close_batch_stitcher_when_done: null,
      gpu_default: "if_available",
      gpu_device_id: "metal:apple-m3-max",
      cache_dir: "/profile/cache",
      scratch_dir: "/profile/scratch",
      cache_max_mb: 8192,
      preview_preset: "balanced",
      thread_count: { mode: "auto" },
      autosave_enabled: true,
      autosave_interval_sec: 30,
      autosave_keep_n: 50,
      project_backup_keep_n: 25,
      monitor_color_preview: {
        mode: "off",
        manual_profile: null,
        per_monitor_profiles: {},
      },
      hooks: {
        enabled: true,
        acknowledged_risks: true,
        allow_user_config: true,
        allow_project_config: true,
      },
    },
  } as ProjectStateResponse;
}

function createJobs(): JobSummary[] {
  return Array.from({ length: 36 }, (_, index) => {
    const statuses = ["succeeded", "running", "queued", "failed"] as const;
    // Emit the REAL backend job kinds so TS filters (jobKinds.ts) are
    // exercised exactly as in the shipped app.
    const kind = index % 2 === 0 ? "create_panorama" : "align_images";
    const status = kind === "align_images" ? "succeeded" : statuses[index % statuses.length];
    return {
      id: `job-${index + 1}`,
      kind,
      status,
      progress:
        status === "succeeded" ? 1 : status === "running" ? 0.58 : status === "queued" ? 0 : 1,
      started_at: `2026-03-22T${String(8 + (index % 10)).padStart(2, "0")}:${String((index * 7) % 60).padStart(2, "0")}:00Z`,
      finished_at:
        status === "running" || status === "queued"
          ? null
          : `2026-03-22T${String(9 + (index % 10)).padStart(2, "0")}:${String((index * 7 + 5) % 60).padStart(2, "0")}:00Z`,
      message:
        status === "running"
          ? "Blending overlap tiles"
          : status === "queued"
            ? "Waiting for GPU slot"
            : status === "failed"
              ? "Control point verification failed"
              : "Completed",
    };
  });
}

function createJobDetails(jobs: JobSummary[]): Record<string, JobDetail> {
  return Object.fromEntries(
    jobs.map((job) => [
      job.id,
      {
        job,
        logs: [
          { ts: "2026-03-22T09:10:00Z", level: "info", message: "Starting profile harness job." },
          { ts: "2026-03-22T09:10:04Z", level: "info", message: `Stage ${job.kind} prepared.` },
          {
            ts: "2026-03-22T09:10:19Z",
            level: job.status === "failed" ? "error" : "info",
            message: job.message ?? "Job running.",
          },
        ],
        result_json: JSON.stringify(PROFILE_JOB_RESULT),
      },
    ]),
  );
}

function createBatchJobs(): BatchListJob[] {
  return Array.from({ length: 18 }, (_, index) => ({
    id: `batch-job-${index + 1}`,
    name: `Capture ${String(index + 1).padStart(2, "0")}`,
    project_path: `/profile/batch/project-${String(index + 1).padStart(2, "0")}.aurastitch.json`,
    output_dir: `/profile/batch/out-${String(index + 1).padStart(2, "0")}`,
    status:
      index % 5 === 0
        ? "failed"
        : index % 4 === 0
          ? "running"
          : index % 3 === 0
            ? "pending"
            : "done",
    attempts: index % 3,
    last_error: index % 5 === 0 ? "Lens metadata mismatch" : null,
    last_error_code: index % 5 === 0 ? "lens_metadata_mismatch" : null,
    started_at: `2026-03-22T${String(7 + (index % 6)).padStart(2, "0")}:00:00Z`,
    finished_at:
      index % 4 === 0 || index % 3 === 0
        ? null
        : `2026-03-22T${String(8 + (index % 6)).padStart(2, "0")}:20:00Z`,
  }));
}

export function createProfileData(): MutableProfileData {
  const state = createLargeProjectState();
  const jobs = createJobs();
  const batchJobs = createBatchJobs();
  const batchDetail: BatchListDetail = {
    path: PROFILE_BATCH_PATH,
    total_jobs: batchJobs.length,
    pending_jobs: batchJobs.filter((job) => job.status === "pending").length,
    running_jobs: batchJobs.filter((job) => job.status === "running").length,
    done_jobs: batchJobs.filter((job) => job.status === "done").length,
    failed_jobs: batchJobs.filter((job) => job.status === "failed").length,
    recovery_note: "Recovered queue state from the previous session snapshot.",
    jobs: batchJobs,
  };

  return {
    state,
    jobs,
    jobDetails: createJobDetails(jobs),
    recipes: [
      {
        id: "fast-preview",
        name: "Fast preview",
        description: "Speed-first profile for large capture sets",
        app_version_min: "0.1.0",
        explanation_md:
          "Uses conservative overlap and reduced blend quality for preview iterations.",
      },
    ],
    lensDb: {
      entries: [
        {
          stable_id: "sony-ilce-7rm5-fe-24-70",
          display_name: "Sony ILCE-7RM5 / FE 24-70mm F2.8 GM II",
          camera_make: "Sony",
          camera_model: "ILCE-7RM5",
          lens_model: "FE 24-70mm F2.8 GM II",
          variants: [
            {
              stable_id: "24mm-default",
              label: "24 mm",
              key: { focal_length_mm: 24 },
              params: {
                fx: 6048,
                fy: 6048,
                cx: 4095.5,
                cy: 2730.5,
                k1: -0.018,
                k2: 0.001,
                k3: 0,
                p1: 0,
                p2: 0,
              },
            },
            {
              stable_id: "35mm-default",
              label: "35 mm",
              key: { focal_length_mm: 35 },
              params: {
                fx: 6048,
                fy: 6048,
                cx: 4095.5,
                cy: 2730.5,
                k1: -0.012,
                k2: 0,
                k3: 0,
                p1: 0,
                p2: 0,
              },
            },
          ],
        },
        {
          stable_id: "profilecam-override-prime",
          display_name: "ProfileCam / Profile Prime",
          camera_make: "ProfileCam",
          camera_model: "Override 0",
          lens_model: "Profile Prime",
          variants: [
            {
              stable_id: "default",
              label: null,
              key: { focal_length_mm: null },
              params: {
                fx: 3800,
                fy: 3800,
                cx: 2047.5,
                cy: 1365.5,
                k1: -0.02,
                k2: 0,
                k3: 0,
                p1: 0,
                p2: 0,
              },
            },
          ],
        },
      ],
      backups: 0,
    },
    cameraDb: {
      entries: [
        {
          stable_id: "factory:cam-ricoh-theta-v",
          make: "Ricoh",
          model: "THETA V",
          sensor_diagonal_mm: 7.66,
          origin: "factory",
          source: "Ricoh THETA V specifications (support.ricoh360.com); 1/2.3-inch CMOS x2",
        },
        {
          stable_id: "samsung:sm-s911b",
          make: "samsung",
          model: "SM-S911B",
          sensor_diagonal_mm: 5.7,
          origin: "user",
          source: null,
        },
        {
          stable_id: "sony:ilce-7rm5",
          make: "Sony",
          model: "ILCE-7RM5",
          sensor_diagonal_mm: 43.3,
          origin: "user",
          source: null,
        },
      ],
    },
    batchLists: {
      [PROFILE_BATCH_PATH]: batchDetail,
    },
    masks: {},
    dialogs: {
      nextOpen: undefined,
      nextSave: undefined,
      files: new Map(),
      calls: [],
      savedMasks: [],
      loadedMasks: [],
    },
    queueStatusByPath: {
      [PROFILE_BATCH_PATH]: {
        state_path: PROFILE_BATCH_PATH,
        running: true,
        paused: false,
        cancel_requested: false,
        job_id: batchJobs.find((job) => job.status === "running")?.id ?? null,
      },
    },
  };
}

/**
 * Deterministic synthetic control-point set (browser-mock): ~23 pair points
 * over the first seven images so the control point panel and the table dock show
 * realistic content (numbered chips across multiple pairs).
 */
function createMockControlPoints(): NonNullable<ProjectStateResponse["project"]["control_points"]> {
  const pairs: Array<[number, number]> = [
    [0, 1],
    [1, 2],
    [2, 3],
    [3, 4],
    [4, 5],
    [0, 2],
    [1, 3],
  ];
  const points: ControlPointV1[] = [];
  let n = 0;
  for (const [image_i, image_j] of pairs) {
    const count = 3 + ((image_i + image_j) % 2);
    for (let k = 0; k < count; k += 1) {
      n += 1;
      const x = 240 + ((n * 137) % 1330);
      const y = 160 + ((n * 219) % 880);
      const dx = ((n % 5) - 2) * 6;
      const dy = ((n % 3) - 1) * 4;
      points.push({
        id: `browser-mock-cp-${n}`,
        image_i,
        image_j,
        point_i: [x, y],
        point_j: [x + dx, y + dy],
        enabled: true,
        weight: 1,
      });
    }
  }
  return { version: 1, points };
}
