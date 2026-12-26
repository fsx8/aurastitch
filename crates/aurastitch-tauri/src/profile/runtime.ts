import { mockConvertFileSrc, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type {
  JobDetail,
  JobSummary,
  LaunchContextResponse,
  ProjectStateResponse,
  RecipeSummary,
} from "../app/types";
import type { StitchMode } from "../app/types/editor";
import type { ProjectOptimizeV1 } from "../app/types/editor";
import type { BatchListJobResponse, ControlPointV1 } from "../app/types/project";
import type { UiModeTabId } from "../uiMode";
import { normalizeUiTabId } from "../uiMode";
import {
  rotationMatrixFromYawPitchRollDeg,
  yawPitchRollDegFromRotationMatrix,
} from "../workbench/math/euler";

// Self-contained mock types (the retired batch-center module's aliases were
// re-pointed at the canonical shapes in app/types/project.ts).
type BatchListJob = BatchListJobResponse;
type BatchListDetail = import("../app/types/project").BatchListDetailResponse;
type QueueStatus = {
  state_path: string;
  running: boolean;
  paused: boolean;
  cancel_requested: boolean;
  job_id: string | null;
};

type ProfileScenario = "large-project";
type MockLensDbVariant = {
  stable_id: string;
  label: string | null;
  key: { focal_length_mm: number | null };
  params: Record<string, number>;
};

type MockLensDbEntry = {
  stable_id: string;
  display_name: string;
  camera_make: string | null;
  camera_model: string;
  lens_model: string;
  variants: MockLensDbVariant[];
  /** "factory" marks bundled read-only factory entries; absent for user entries. */
  provenance?: string;
};

/** One recorded brush dab of the mock's in-memory mask (source-image px). */
type MockMaskDab = {
  x: number;
  y: number;
  radius: number;
  channel: number;
  value: number;
  hardness: number;
};

/** Per-image mask state the browser-mock tracks so Load/Save/overlay flows
 * have deterministic content (the real raster lives in the Rust backend). */
type MockMaskState = {
  dabs: MockMaskDab[];
  /** Whole-canvas floods recorded from `mask_fill`. */
  fills: { channel: number; value: number }[];
  /** Content loaded through `mask_load_png` (base64 PNG from the fake file
   * store); served verbatim by `mask_get_overlay` until cleared. */
  loadedPngBase64: string | null;
};

/** Scriptable fake-dialog state: presettable next results, a virtual file
 * store backing the picked paths, and captured traffic for e2e assertions. */
type MockDialogState = {
  /** Preset for the next `dialog_open_files` (`undefined` = no preset, serve
   * the canned default; `null` = scripted cancel). Consumed once. */
  nextOpen: string[] | null | undefined;
  /** Preset for the next `dialog_save_file` (same semantics as `nextOpen`). */
  nextSave: string | null | undefined;
  /** Virtual file store (path -> base64 PNG) the Load flow reads from. */
  files: Map<string, string>;
  /** Every dialog IPC call in order (command + args). */
  calls: { command: string; args: Record<string, unknown> }[];
  /** `mask_save_png` captures: the picked path + the mock's synthesized raster. */
  savedMasks: { image_id: number; out_path: string; png_base64: string }[];
  /** `mask_load_png` captures. */
  loadedMasks: { image_id: number; path: string }[];
};

/** The e2e-scripting API exposed as `window.__AURASTITCH_MOCK_DIALOGS__`. */
export type MockDialogFake = {
  /** Preset the next `dialog_open_files` result (null = cancel); one-shot. */
  setNextOpen(paths: string[] | null): void;
  /** Preset the next `dialog_save_file` result (null = cancel); one-shot. */
  setNextSave(path: string | null): void;
  /** Seed the virtual file store so a picked path has deterministic content. */
  setFile(path: string, pngBase64: string): void;
  /** Readonly views (call order preserved). */
  readonly calls: MockDialogState["calls"];
  readonly savedMasks: MockDialogState["savedMasks"];
  readonly loadedMasks: MockDialogState["loadedMasks"];
  /** Clear presets, captures and the file store (mask rasters stay). */
  reset(): void;
};

type MutableProfileData = {
  state: ProjectStateResponse;
  jobs: JobSummary[];
  jobDetails: Record<string, JobDetail>;
  recipes: RecipeSummary[];
  batchLists: Record<string, BatchListDetail>;
  queueStatusByPath: Record<string, QueueStatus>;
  lensDb: { entries: MockLensDbEntry[]; backups: number };
  cameraDb: { entries: MockCameraDbEntry[] };
  masks: Record<number, MockMaskState>;
  dialogs: MockDialogState;
};

type MockCameraDbEntry = {
  stable_id: string;
  make: string;
  model: string;
  sensor_diagonal_mm: number;
  origin: "user" | "factory";
  source: string | null;
};

type ProfileGlobals = {
  scenario: ProfileScenario;
  selectedTab: UiModeTabId;
  imageCount: number;
  jobCount: number;
};

declare global {
  interface Window {
    __AURASTITCH_PROFILE__?: ProfileGlobals;
    /** Scriptable fake open/save file dialogs (mask Load/Save e2e and any
     * picker-driven flow). Present only after `installBrowserMockRuntime`. */
    __AURASTITCH_MOCK_DIALOGS__?: MockDialogFake;
  }
}

const PROFILE_PROJECT_PATH = "/profile/large-project.aurastitch.json";
const PROFILE_BATCH_PATH = "/profile/large-project.batch.json";
// 512x256 synthetic panorama stand-in: a real intrinsic size so the editor
// canvas renders at its natural aspect under width:auto sizing.
const PROFILE_PREVIEW_PNG_BASE64 =
  "iVBORw0KGgoAAAANSUhEUgAAAgAAAAEACAYAAADFkM5nAAAOZUlEQVR4AezZy4pcVQAF0KL+IkIgIAQHmWTkH/oJzp068DfUURAcBEEMCgr+hOaddHc9bt17zj2PvcTOo7vq3rPXru7edI4//Pjyv+S3b779Tv7g14D+vf59/cv9HpD++X88+I8AAQIECBAIEzgcDIC4ygUmQIAAAQIGgNcAAQIECBCIE3gT2E8A3ih4I0CAAAECYQIGQFjh4hIgQIBAusC7/AbAOwe/EiBAgACBKAEDIKpuYQkQIEAgXeBDfgPgg4TfCRAgQIBAkIABEFS2qAQIECCQLvApvwHwycKfCBAgQIBAjIABEFO1oAQIECCQLvB5fgPgcw1/JkCAAAECIQIGQEjRYhIgQIBAusDd/AbAXQ9/I0CAAAECEQIGQETNQhIgQIBAusD9/AbAfRF/J0CAAAECAQIGQEDJIhIgQIBAusDD/AbAQxPvIUCAAAEC0wsYANNXLCABAgQIpAucym8AnFLxPgIECBAgMLmAATB5weIRIECAQLrA6fwGwGkX7yVAgAABAlMLGABT1yscAQIECKQLnMtvAJyT8X4CBAgQIDCxgAEwcbmiESBAgEC6wPn8BsB5Gx8hQIAAAQLTChgA01YrGAECBAikC1zKbwBc0vExAgQIECAwqYABMGmxYhEgQIBAusDl/AbAZR8fJUCAAAECUwoYAFPWKhQBAgQIpAtcy28AXBPycQIECBAgMKGAATBhqSIRIECAQLrA9fwGwHUjjyBAgAABAtMJGADTVSoQAQIECKQLLMlvACxR8hgCBAgQIDCZgAEwWaHiECBAgEC6wLL8BsAyJ48iQIAAAQJTCRgAU9UpDAECBAikCyzNbwAslfI4AgQIECAwkYABMFGZohAgQIBAusDy/AbAciuPJECAAAEC0wgYANNUKQgBAgQIpAvckt8AuEXLYwkQIECAwCQCBsAkRYpBgAABAukCt+U3AG7z8mgCBAgQIDCFgAEwRY1CECBAgEC6wK35DYBbxTyeAAECBAhMIGAATFCiCAQIECCQLnB7fgPgdjPPIECAAAECwwsYAMNXKAABAgQIpAusyW8ArFHzHAIECBAgMLiAATB4gY5PgAABAukC6/IbAOvcPIsAAQIECAwtYAAMXZ/DEyBAgEC6wNr8BsBaOc8jQIAAAQIDCxgAA5fn6AQIECCQLrA+vwGw3s4zCRAgQIDAsAIGwLDVOTgBAgQIpAtsyW8AbNHzXAIECBAgMKiAATBocY5NgAABAukC2/IbANv8PJsAAQIECAwpYAAMWZtDEyBAgEC6wNb8x5cvfj4kv/396nf5g18D+vf69/Uv93tA+uf/8avnXx+S37548qX8wa8B/Xv9+/qX+z1g7M//7b35J4CtP0PxfAIECBAgMKCAATBgaY5MgAABAtkCJdIbACUUXYMAAQIECAwmYAAMVpjjEiBAgEC6QJn8BkAZR1chQIAAAQJDCRgAQ9XlsAQIECCQLlAqvwFQStJ1CBAgQIDAQAIGwEBlOSoBAgQIpAuUy28AlLN0JQIECBAgMIyAATBMVQ5KgAABAukCJfMbACU1XYsAAQIECAwiYAAMUpRjEiBAgEC6QNn8BkBZT1cjQIAAAQJDCBgAQ9TkkAQIECCQLlA6vwFQWtT1CBAgQIDAAAIGwAAlOSIBAgQIpAuUz28AlDd1RQIECBAg0L2AAdB9RQ5IgAABAukCNfIbADVUXZMAAQIECHQuYAB0XpDjESBAgEC6QJ38BkAdV1clQIAAAQJdCxgAXdfjcAQIECCQLlArvwFQS9Z1CRAgQIBAxwIGQMflOBoBAgQIpAvUy28A1LN1ZQIECBAg0K2AAdBtNQ5GgAABAukCNfMbADV1XZsAAQIECHQqYAB0WoxjESBAgEC6QN38BkBdX1cnQIAAAQJdChgAXdbiUAQIECCQLlA7vwFQW9j1CRAgQIBAhwIGQIelOBIBAgQIpAvUz28A1Dd2BwIECBAg0J2AAdBdJQ5EgAABAukCe+Q3APZQdg8CBAgQINCZgAHQWSGOQ4AAAQLpAvvkNwD2cXYXAgQIECDQlYAB0FUdDkOAAAEC6QJ75TcA9pJ2HwIECBAg0JGAAdBRGY5CgAABAukC++U3APazdicCBAgQINCNgAHQTRUOQoAAAQLpAnvmNwD21HYvAgQIECDQiYAB0EkRjkGAAAEC6QL75jcA9vV2NwIECBAg0IWAAdBFDQ5BgAABAukCe+c3APYWdz8CBAgQINCBgAHQQQmOQIAAAQLpAvvnNwD2N3dHAgQIECDQXMAAaF6BAxAgQIBAukCL/AZAC3X3JECAAAECjQUMgMYFuD0BAgQIpAu0yW8AtHF3VwIECBAg0FTAAGjK7+YECBAgkC7QKr8B0ErefQkQIECAQEMBA6AhvlsTIECAQLpAu/wGQDt7dyZAgAABAs0EDIBm9G5MgAABAukCLfMbAC313ZsAAQIECDQSMAAawbstAQIECKQLtM1vALT1d3cCBAgQINBEwABowu6mBAgQIJAu0Dr/8Y9fvj8kv/3750/yB78G9O/17+tf7veA9M//47PnTw/Jb4+fPJI/+DWgf69/X/9yvwe0/fxv7+6fAFr/DMb9CRAgQIBAAwEDoAG6WxIgQIBAtkAP6Q2AHlpwBgIECBAgsLOAAbAzuNsRIECAQLpAH/kNgD56cAoCBAgQILCrgAGwK7ebESBAgEC6QC/5DYBemnAOAgQIECCwo4ABsCO2WxEgQIBAukA/+Q2AfrpwEgIECBAgsJuAAbAbtRsRIECAQLpAT/kNgJ7acBYCBAgQILCTgAGwE7TbECBAgEC6QF/5DYC++nAaAgQIECCwi4ABsAuzmxAgQIBAukBv+Q2A3hpxHgIECBAgsIOAAbADslsQIECAQLpAf/kNgP46cSICBAgQIFBdwACoTuwGBAgQIJAu0GN+A6DHVpyJAAECBAhUFjAAKgO7PAECBAikC/SZ3wDosxenIkCAAAECVQUMgKq8Lk6AAAEC6QK95jcAem3GuQgQIECAQEUBA6AirksTIECAQLpAv/kNgH67cTICBAgQIFBNwACoRuvCBAgQIJAu0HN+A6DndpyNAAECBAhUEjAAKsG6LAECBAikC/Sd3wDoux+nI0CAAAECVQQMgCqsLkqAAAEC6QK95zcAem/I+QgQIECAQAUBA6ACqksSIECAQLpA//kNgP47ckICBAgQIFBcwAAoTuqCBAgQIJAuMEJ+A2CElpyRAAECBAgUFjAACoO6HAECBAikC4yR3wAYoyenJECAAAECRQUMgKKcLkaAAAEC6QKj5DcARmnKOQkQIECAQEEBA6AgpksRIECAQLrAOPkNgHG6clICBAgQIFBMwAAoRulCBAgQIJAuMFJ+A2CktpyVAAECBAgUEjAACkG6DAECBAikC4yV3wAYqy+nJUCAAAECRQQMgCKMLkKAAAEC6QKj5TcARmvMeQkQIECAQAEBA6AAoksQIECAQLrAePkNgPE6c2ICBAgQILBZwADYTOgCBAgQIJAuMGJ+A2DE1pyZAAECBAhsFDAANgJ6OgECBAikC4yZ3wAYszenJkCAAAECmwQMgE18nkyAAAEC6QKj5jcARm3OuQkQIECAwAYBA2ADnqcSIECAQLrAuPkNgHG7c3ICBAgQILBawABYTeeJBAgQIJAuMHJ+A2Dk9pydAAECBAisFDAAVsJ5GgECBAikC4yd3wAYuz+nJ0CAAAECqwQMgFVsnkSAAAEC6QKj5z/++uK3Q/LbX6/+kT/4NaB/r39f/3K/B6R//h+fPX96SH57/OSR/MGvAf17/fv6l/s9YNvn//hu/glg9J/hOD8BAgQIEFghYACsQPMUAgQIEMgWmCG9ATBDizIQIECAAIEbBQyAG8E8nAABAgTSBebIbwDM0aMUBAgQIEDgJgED4CYuDyZAgACBdIFZ8hsAszQpBwECBAgQuEHAALgBy0MJECBAIF1gnvwGwDxdSkKAAAECBBYLGACLqTyQAAECBNIFZspvAMzUpiwECBAgQGChgAGwEMrDCBAgQCBdYK78BsBcfUpDgAABAgQWCRgAi5g8iAABAgTSBWbLbwDM1qg8BAgQIEBggYABsADJQwgQIEAgXWC+/AbAfJ1KRIAAAQIErgoYAFeJPIAAAQIE0gVmzG8AzNiqTAQIECBA4IqAAXAFyIcJECBAIF1gzvwGwJy9SkWAAAECBC4KGAAXeXyQAAECBNIFZs1vAMzarFwECBAgQOCCgAFwAceHCBAgQCBdYN78BsC83UpGgAABAgTOChgAZ2l8gAABAgTSBWbObwDM3K5sBAgQIEDgjIABcAbGuwkQIEAgXWDu/AbA3P1KR4AAAQIETgoYACdZvJMAAQIE0gVmz28AzN6wfAQIECBA4ISAAXACxbsIECBAIF1g/vwGwPwdS0iAAAECBB4IGAAPSLyDAAECBNIFEvIbAAkty0iAAAECBO4JGAD3QPyVAAECBNIFMvIbABk9S0mAAAECBO4IGAB3OPyFAAECBNIFUvIbAClNy0mAAAECBD4TMAA+w/BHAgQIEEgXyMlvAOR0LSkBAgQIEPgoYAB8pPAHAgQIEEgXSMpvACS1LSsBAgQIEHgvYAC8h/AbAQIECKQLZOU3ALL6lpYAAQIECLwVMADeMviFAAECBNIF0vIbAGmNy0uAAAECBF4LGACvEfxPgAABAukCefkNgLzOJSZAgAABAgcDwIuAAAECBOIFEgEMgMTWZSZAgACBeAEDIP4lAIAAAQLpApn5DYDM3qUmQIAAgXABAyD8BSA+AQIE0gVS8xsAqc3LTYAAAQLRAgZAdP3CEyBAIF0gN78BkNu95AQIECAQLGAABJcvOgECBNIFkvMbAMnty06AAAECsQIGQGz1ghMgQCBdIDu/AZDdv/QECBAgECpgAIQWLzYBAgTSBdLz/w8AAP//iIwj8wAAAAZJREFUAwAkd1HU6pJXCgAAAABJRU5ErkJggg==";
const PROFILE_JOB_RESULT = {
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
const DEFAULT_LAUNCH_CONTEXT: LaunchContextResponse = {
  kind: "none",
  path: null,
  message: null,
  restored_session: false,
};
const DEFAULT_MONITOR_STATUS = {
  current_monitor: null,
  available_monitors: [],
  mode: "off",
  resolved_source: "browser-mock",
  resolved_profile_path: null,
  resolved_profile_description: null,
  applied: false,
  warnings: [],
} as const;
const DEFAULT_GPU_DEVICES = [
  {
    id: "metal:apple-m3-max",
    name: "Apple M3 Max",
    backend: "Metal",
    device_type: "IntegratedGpu",
    vendor: 0,
    device: 0,
  },
];

function clone<T>(value: T): T {
  return structuredClone(value);
}

function inferMockOsName(): "linux" | "macos" | "windows" {
  const platform = navigator.userAgent.toLowerCase();
  if (platform.includes("mac")) return "macos";
  if (platform.includes("win")) return "windows";
  return "linux";
}

function normalizeTab(value: string | null): UiModeTabId {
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

function readGlParityFixture(searchParams: URLSearchParams): GlParityFixtureGlobal | null {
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
      theme: null,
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
      updates: { auto_check: false },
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

function createProfileData(): MutableProfileData {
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

function reorderImagesByIds(images: ProjectStateResponse["project"]["images"], newOrder: number[]) {
  const byId = new Map(images.map((image) => [image.id, image]));
  return newOrder
    .map((id) => byId.get(id))
    .filter((image): image is (typeof images)[number] => !!image);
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

/**
 * Deterministic mock per-CP residual: the pair displacement in px, one
 * decimal. Behaves like a real residual for UI purposes (per-CP, stable,
 * changes when the point moves) without a solver in the harness.
 */
function mockCpErrorPx(point: { point_i: [number, number]; point_j: [number, number] }): number {
  const dx = point.point_j[0] - point.point_i[0];
  const dy = point.point_j[1] - point.point_i[1];
  return Math.round(Math.hypot(dx, dy) * 10) / 10;
}

function mockCpList(data: MutableProfileData, imageI?: number, imageJ?: number) {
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
function advanceMockJobs(jobs: JobSummary[], data?: MutableProfileData): JobSummary[] {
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

function createSyntheticJob(kind: string, jobs: JobSummary[]): JobSummary {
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

function createLoadImagePreviewResponse(path: string) {
  const match = path.match(/capture-(\d+)/);
  const index = Number(match?.[1] ?? "1");
  const originalWidth = 8192;
  const originalHeight = index % 3 === 0 ? 5464 : 4096;
  const previewWidth = 2048;
  const previewHeight = Math.max(1024, Math.round((previewWidth / originalWidth) * originalHeight));
  return {
    png_base64: PROFILE_PREVIEW_PNG_BASE64,
    original_width: originalWidth,
    original_height: originalHeight,
    preview_width: previewWidth,
    preview_height: previewHeight,
  };
}

/**
 * Synthetic Detail Viewer sample (browser-mock only): a deterministic 512²
 * "detail patch" with a soft gradient and sample grid, so the Detail Viewer window
 * shows a plausible 1:1 view without the desktop render backend.
 */
/**
 * Synthetic vignetting-curve preview for the Exposure panel (browser-mock
 * only, real browser canvas): dark grid + gently falling violet curve, the
 * panel's plot style. The desktop command renders the actual fitted curve.
 */
function createVignettingCurvePngBase64(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 480;
  canvas.height = 320;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  ctx.fillStyle = "#161616";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.strokeStyle = "#393939";
  ctx.lineWidth = 1;
  for (let i = 1; i < 8; i += 1) {
    const x = (i * canvas.width) / 8;
    ctx.beginPath();
    ctx.moveTo(x, 0);
    ctx.lineTo(x, canvas.height);
    ctx.stroke();
  }
  for (let i = 1; i < 5; i += 1) {
    const y = (i * canvas.height) / 5;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(canvas.width, y);
    ctx.stroke();
  }
  ctx.strokeStyle = "#c3a4f7";
  ctx.lineWidth = 2;
  ctx.beginPath();
  for (let x = 0; x <= canvas.width; x += 2) {
    const t = x / canvas.width;
    // A slightly falling vignetting fallback curve (1 at center, ~0.94 at
    // the edge) so the top line stays nearly flat.
    const y = canvas.height * (0.12 + 0.78 * (1 - 0.06 * t * t));
    if (x === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  }
  ctx.stroke();
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

function createMockDetailPngBase64(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 512;
  canvas.height = 512;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const grad = ctx.createLinearGradient(0, 0, canvas.width, canvas.height);
  grad.addColorStop(0, "hsl(210 28% 58%)");
  grad.addColorStop(1, "hsl(30 34% 40%)");
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.strokeStyle = "rgba(255, 255, 255, 0.25)";
  ctx.lineWidth = 1;
  for (let i = 32; i < canvas.width; i += 32) {
    ctx.beginPath();
    ctx.moveTo(i, 0);
    ctx.lineTo(i, canvas.height);
    ctx.moveTo(0, i);
    ctx.lineTo(canvas.width, i);
    ctx.stroke();
  }
  ctx.strokeStyle = "rgba(0, 0, 0, 0.65)";
  ctx.beginPath();
  ctx.moveTo(canvas.width / 2 - 24, canvas.height / 2);
  ctx.lineTo(canvas.width / 2 + 24, canvas.height / 2);
  ctx.moveTo(canvas.width / 2, canvas.height / 2 - 24);
  ctx.lineTo(canvas.width / 2, canvas.height / 2 + 24);
  ctx.stroke();
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

/**
 * Synthetic per-image thumbnail for the Image Parameters panel (browser-mock
 * only, real browser canvas). The warped variant is drawn with transparent
 * margins so the panel's checkerboard backing shows as in the finished output.
 */
function createMockThumbPngBase64(imageId: number, warped: boolean): string {
  const canvas = document.createElement("canvas");
  canvas.width = 96;
  canvas.height = warped ? 76 : 64;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const hue = (imageId * 37) % 360;
  if (warped) {
    const grad = ctx.createLinearGradient(0, 0, 0, canvas.height);
    grad.addColorStop(0, `hsl(${hue} 35% 62%)`);
    grad.addColorStop(1, `hsl(${hue} 45% 26%)`);
    ctx.fillStyle = grad;
    ctx.save();
    ctx.translate(canvas.width / 2, canvas.height / 2);
    ctx.rotate(((imageId % 5) - 2) * 0.06);
    ctx.fillRect(
      -canvas.width / 2 + 9,
      -canvas.height / 2 + 6,
      canvas.width - 18,
      canvas.height - 12,
    );
    ctx.restore();
  } else {
    ctx.fillStyle = `hsl(${hue} 32% 48%)`;
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.fillStyle = `hsl(${hue} 42% 28%)`;
    ctx.fillRect(
      0,
      Math.round(canvas.height * 0.62),
      canvas.width,
      Math.round(canvas.height * 0.38),
    );
  }
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

function createMaskOverlayResponse() {
  return {
    png_base64: PROFILE_PREVIEW_PNG_BASE64,
  };
}

/** Raster size of the mock's synthesized mask PNGs (small but pixel-assertable;
 * dab coordinates are mapped proportionally from the mock's 8192-wide source
 * images, mirroring the preview-size convention of the other mock PNGs). */
const MOCK_MASK_PNG_WIDTH = 96;
const MOCK_MASK_PNG_HEIGHT = 64;
const MOCK_MASK_SOURCE_WIDTH = 8192;

function mockMaskStateFor(data: MutableProfileData, imageId: number): MockMaskState {
  const existing = data.masks[imageId];
  if (existing) return existing;
  const created: MockMaskState = { dabs: [], fills: [], loadedPngBase64: null };
  data.masks[imageId] = created;
  return created;
}

/**
 * Synthesize the mock's mask raster for one image (browser-mock only, real
 * browser canvas): recorded fills first, then brush dabs — red channel paints
 * opaque red, green opaque green, value 0 erases (destination-out), dabs use
 * the same hard/soft radial falloff the real backend applies. Deterministic
 * given the recorded strokes; falls back to the static synthetic PNG where
 * Canvas 2D is unavailable (vitest/jsdom), which is still a valid PNG.
 */
function createMockMaskPngBase64(data: MutableProfileData, imageId: number): string {
  const mask = data.masks[imageId];
  if (!mask || (mask.dabs.length === 0 && mask.fills.length === 0)) {
    return PROFILE_PREVIEW_PNG_BASE64;
  }
  const canvas = document.createElement("canvas");
  canvas.width = MOCK_MASK_PNG_WIDTH;
  canvas.height = MOCK_MASK_PNG_HEIGHT;
  const ctx = canvas.getContext("2d");
  if (!ctx) return PROFILE_PREVIEW_PNG_BASE64;
  const scaleX = MOCK_MASK_PNG_WIDTH / MOCK_MASK_SOURCE_WIDTH;
  const scaleY = MOCK_MASK_PNG_HEIGHT / MOCK_MASK_SOURCE_WIDTH;
  const dabColor = (channel: number) => (channel === 0 ? "#ff0000" : "#00ff00");
  for (const fill of mask.fills) {
    if (fill.value === 0) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      continue;
    }
    ctx.globalCompositeOperation = "source-over";
    ctx.fillStyle = dabColor(fill.channel);
    ctx.fillRect(0, 0, canvas.width, canvas.height);
  }
  for (const dab of mask.dabs) {
    const px = dab.x * scaleX;
    const py = dab.y * scaleY;
    const r = Math.max(1, dab.radius * scaleX);
    let color: string;
    if (dab.value === 0) {
      ctx.globalCompositeOperation = "destination-out";
      color = "#000000";
    } else {
      ctx.globalCompositeOperation = "source-over";
      color = dabColor(dab.channel);
    }
    // Hard/soft falloff identical in shape to the stroke-session preview:
    // full opacity inside the hardness plateau, linear to 0 at the rim.
    const hardness = Math.min(1, Math.max(0, dab.hardness));
    const gradient = ctx.createRadialGradient(px, py, r * hardness, px, py, r);
    gradient.addColorStop(0, color);
    gradient.addColorStop(1, "rgba(0, 0, 0, 0)");
    ctx.fillStyle = gradient;
    ctx.beginPath();
    ctx.arc(px, py, r, 0, Math.PI * 2);
    ctx.fill();
  }
  const dataUrl = canvas.toDataURL("image/png");
  const comma = dataUrl.indexOf(",");
  return comma >= 0 ? dataUrl.slice(comma + 1) : PROFILE_PREVIEW_PNG_BASE64;
}

/** Per-image `mask_get_overlay`: serve loaded PNG content verbatim, else the
 * synthesized painted raster, else the historical static synthetic overlay
 * (untouched projects keep byte-identical mock responses). */
function createMaskOverlayResponseFor(data: MutableProfileData, args: Record<string, unknown>) {
  const mask = data.masks[Number(args.image_id ?? 0)];
  const pngBase64 =
    mask?.loadedPngBase64 ?? createMockMaskPngBase64(data, Number(args.image_id ?? 0));
  if (pngBase64 === PROFILE_PREVIEW_PNG_BASE64) return createMaskOverlayResponse();
  return { png_base64: pngBase64 };
}

/**
 * Seam-constraint mocks (seam-editing E2). The overlay answers with the
 * authored-canvas dims sidecar (constraints_present so consumers can skip
 * drawing an empty raster); the mutations flip the mocked project's
 * `seam_constraints` marker so the tool surfaces react like the desktop
 * backend's (dirty flag included).
 */
function handleSeamConstraintMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "seam_constraint_get_overlay": {
      const constraints = data.state.project.seam_constraints;
      return {
        png_base64: PROFILE_PREVIEW_PNG_BASE64,
        width: constraints?.canvas_width ?? data.state.project.editor.output_width,
        height: constraints?.canvas_height ?? data.state.project.editor.output_height,
        constraints_present: !!constraints,
      };
    }
    case "seam_constraint_apply_stroke": {
      const canvasWidth = Number(args.canvas_width ?? data.state.project.editor.output_width);
      const canvasHeight = Number(args.canvas_height ?? data.state.project.editor.output_height);
      const dabCount = Array.isArray(args.dabs) ? args.dabs.length : 0;
      data.state = markDirty({
        ...data.state,
        project: {
          ...data.state.project,
          seam_constraints: {
            canvas_width: canvasWidth,
            canvas_height: canvasHeight,
            layer: {
              path: "assets/seam_constraints_browser-mock.png",
              content_hash: `mock-${dabCount}-${String(args.image_id ?? "?")}`,
              width: canvasWidth,
              height: canvasHeight,
            },
          },
        },
      });
      return clone(data.state);
    }
    case "seam_constraint_clear":
      data.state = markDirty({
        ...data.state,
        project: { ...data.state.project, seam_constraints: null },
      });
      return clone(data.state);
    default:
      return undefined;
  }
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

function createMetadataFixPreview(path: string, args: Record<string, unknown>) {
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

function createHelpPage(docPath: string) {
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

function createOpenPathPlan(paths: string[]) {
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

function createControlPointAssistantReport(state: ProjectStateResponse) {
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

function createResponseCurveEstimate(state: ProjectStateResponse, bracketId: string) {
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

function createLensDbAutoMatchResponse() {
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

function createBatchBuilderPlan(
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

function markDirty(state: ProjectStateResponse) {
  return {
    ...state,
    dirty: true,
    undo: {
      ...state.undo,
      can_undo: true,
      undo_len: (state.undo?.undo_len ?? 0) + 1,
    },
  };
}

function installStorageSeed(tab: UiModeTabId, state: ProjectStateResponse) {
  localStorage.setItem("aurastitch.tab.untitled", tab);
  localStorage.setItem(`aurastitch.tab.${state.project_path ?? "untitled"}`, tab);
}

function updateProjectState(
  data: MutableProfileData,
  updater: (state: ProjectStateResponse) => ProjectStateResponse,
) {
  data.state = updater(data.state);
  return clone(data.state);
}

function handleProjectMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "project_set_metadata_placement_level_from_lines":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            metadata_placement: {
              ...(state.project.metadata_placement ?? {
                enabled: true,
                already_positioned_mode: "auto",
                detected_already_positioned: false,
                images: {},
              }),
              level_from_lines: Boolean(args.enabled),
            },
          },
        }),
      );
    case "project_set_image_enabled":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              image.id === Number(args.image_id)
                ? { ...image, enabled: Boolean(args.enabled) }
                : image,
            ),
          },
        }),
      );
    case "project_set_images_enabled": {
      const ids = new Set(((args.image_ids as number[]) ?? []).map(Number));
      const enabled = Boolean(args.enabled);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              ids.has(image.id) ? { ...image, enabled } : image,
            ),
          },
        }),
      );
    }
    case "metadata_set_output":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            metadata: {
              ...state.project.metadata,
              use_source_gps:
                args.use_source_gps === undefined
                  ? (state.project.metadata?.use_source_gps ?? null)
                  : (args.use_source_gps as boolean | null),
              use_source_orientation:
                args.use_source_orientation === undefined
                  ? (state.project.metadata?.use_source_orientation ?? null)
                  : (args.use_source_orientation as boolean | null),
              resolution_ppi:
                args.resolution_ppi === undefined
                  ? (state.project.metadata?.resolution_ppi ?? null)
                  : (args.resolution_ppi as number | null),
            },
          },
        }),
      );
    case "project_set_image_viewpoint_correction":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) =>
              image.id === Number(args.image_id)
                ? { ...image, viewpoint_correction: Boolean(args.enabled) }
                : image,
            ),
          },
        }),
      );
    case "project_set_image_pose": {
      const poseImageId = Number(args.image_id);
      return updateProjectState(data, (state) => {
        const solution = state.project.camera_solution;
        const pose = solution?.poses[String(poseImageId)];
        if (!solution || !pose) {
          throw new Error("No camera solution: run Align before editing image poses");
        }
        const [curYaw, curPitch, curRoll] = yawPitchRollDegFromRotationMatrix(pose.rotation);
        const yaw = args.yaw_deg == null ? curYaw : Number(args.yaw_deg);
        const pitch = args.pitch_deg == null ? curPitch : Number(args.pitch_deg);
        const roll = args.roll_deg == null ? curRoll : Number(args.roll_deg);
        return markDirty({
          ...state,
          project: {
            ...state.project,
            camera_solution: {
              ...solution,
              poses: {
                ...solution.poses,
                [String(poseImageId)]: {
                  ...pose,
                  rotation: rotationMatrixFromYawPitchRollDeg(yaw, pitch, roll),
                },
              },
            },
          },
        });
      });
    }
    case "project_set_image_photometric": {
      const photoIds = (args.image_ids as number[]) ?? [];
      const curveMode = args.response_curve_mode as string | null | undefined;
      return updateProjectState(data, (state) => {
        let curves = state.project.image_response_curves ?? {};
        if (curveMode != null) {
          curves = { ...curves };
          for (const id of photoIds) {
            if (curveMode === "auto") {
              delete curves[String(id)];
            } else if (curveMode === "linear") {
              curves[String(id)] = "linear";
            } else if (curveMode === "explicit") {
              curves[String(id)] = {
                explicit: { asset_id: String(args.response_curve_asset_id ?? "") },
              };
            }
          }
        }
        return markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.map((image) => {
              if (!photoIds.includes(image.id)) return image;
              const next = { ...image };
              if (args.exposure_value != null) next.exposure_value = Number(args.exposure_value);
              if (args.exposure_offset_stops != null) {
                const gain = 2 ** Number(args.exposure_offset_stops);
                next.exposure_gain_rgb = [gain, gain, gain];
              }
              if (args.kelvin_offset != null) {
                next.wb_kelvin_offset = Math.trunc(Number(args.kelvin_offset));
              }
              if (args.tint_offset != null) next.wb_tint_offset = Number(args.tint_offset);
              if (args.blend_priority != null) {
                // Blend Priority (neutral 100), same clamp as
                // the backend command.
                const p = Number(args.blend_priority);
                next.blend_priority = Number.isFinite(p)
                  ? Math.min(10000, Math.max(0, Math.round(p)))
                  : 100;
              }
              return next;
            }),
            image_response_curves: curves,
          },
        });
      });
    }
    case "project_remove_images": {
      const removed = new Set((args.image_ids as number[]) ?? []);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: state.project.images.filter((image) => !removed.has(image.id)),
          },
        }),
      );
    }
    case "project_reorder_images":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: reorderImagesByIds(state.project.images, (args.new_order as number[]) ?? []),
          },
        }),
      );
    case "project_add_images": {
      const existingMax = Math.max(...data.state.project.images.map((image) => image.id), 0);
      const paths = ((args.paths as string[]) ?? []).filter(Boolean);
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            images: [
              ...state.project.images,
              ...paths.map((path, index) => ({
                id: existingMax + index + 1,
                image: { path },
                enabled: true,
                lens_group_id: null,
                exposure_group_id: null,
                wb_group_id: null,
                wb_kelvin_offset: 0,
                wb_tint_offset: 0,
                viewpoint_correction: false,
              })),
            ],
          },
        }),
      );
    }
    case "project_set_photometric":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            photometric:
              (args.photometric as ProjectStateResponse["project"]["photometric"] | undefined) ??
              (args.settings as ProjectStateResponse["project"]["photometric"] | undefined) ??
              state.project.photometric,
            optimize:
              (args.optimize as ProjectOptimizeV1 | null | undefined) ?? state.project.optimize,
          },
        }),
      );
    // The Create panel's Advanced output-color-space dropdown.
    // Backend semantics (`project_set_output_color_profiles`): a null
    // argument CLEARS the profile (falls back to the legacy default) — the
    // browser-mock mirrors that exactly.
    case "project_set_output_color_profiles":
      return updateProjectState(data, (state) => {
        const output = state.project.output ?? {
          format: "png",
          colorspace: "srgb",
          input_assume: "srgb",
        };
        return markDirty({
          ...state,
          project: {
            ...state.project,
            output: {
              ...output,
              ldr_profile:
                args.ldr_profile == null ? null : String(args.ldr_profile).trim() || null,
              hdr_profile:
                args.hdr_profile == null ? null : String(args.hdr_profile).trim() || null,
            },
          },
        });
      });
    // "Send Temporary Copy to Batch Stitcher" snapshot path.
    case "project_save_temporary_copy":
      return `/profile/config/temporary-copies/large-project-send-${Date.now()}.project.json`;
    case "project_auto_detect_brackets":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            photometric: {
              ...state.project.photometric,
              hdr_workflow: "merge_to_hdr",
            },
          },
        }),
      );
    case "project_set_control_point_assistant":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            control_point_assistant: {
              ...state.project.control_point_assistant,
              ...Object.fromEntries(
                Object.entries(args).filter(([, value]) => value !== null && value !== undefined),
              ),
            },
          },
        }),
      );
    // ---- control-point editing ----
    case "cp_list":
      return mockCpList(
        data,
        args.image_i == null ? undefined : Number(args.image_i),
        args.image_j == null ? undefined : Number(args.image_j),
      );
    case "cp_add": {
      const imageI = Number(args.image_i);
      const imageJ = Number(args.image_j);
      const pointI = args.point_i as [number, number];
      const pointJ = args.point_j as [number, number];
      return updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        if (cps && cps.version !== 1) {
          throw new Error("cp_add supports the pair (V1) control-point representation");
        }
        const existing: ControlPointV1[] = cps && cps.version === 1 ? [...cps.points] : [];
        existing.push({
          id: `browser-mock-cp-${existing.length + 1}`,
          image_i: imageI,
          image_j: imageJ,
          point_i: pointI,
          point_j: pointJ,
          enabled: true,
          // Backend stores None and resolves the manual default (3.0) at
          // solve time; storing 1 here under-weighted manual CPs in mocks.
          weight: null,
        });
        return markDirty({
          ...state,
          solution_stale: true,
          project: { ...state.project, control_points: { version: 1, points: existing } },
        });
      });
    }
    case "cp_delete":
    case "cp_delete_worst": {
      let deleteIndex = Number(args.cp_index ?? NaN);
      if (cmd === "cp_delete_worst") {
        const listed = mockCpList(data).points.filter((point) => point.error_px != null);
        if (listed.length === 0) {
          throw new Error("no control-point residuals available: align the project first");
        }
        deleteIndex = listed.reduce((worst, point) =>
          (point.error_px ?? 0) > (worst.error_px ?? 0) ? point : worst,
        ).index;
      }
      return updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        const points = cps && cps.version === 1 ? cps.points : [];
        if (deleteIndex < 0 || deleteIndex >= points.length) {
          throw new Error("control point index out of range");
        }
        const remaining = points.filter((_, index) => index !== deleteIndex);
        return markDirty({
          ...state,
          solution_stale: true,
          project: {
            ...state.project,
            control_points: remaining.length > 0 ? { version: 1, points: remaining } : null,
          },
        });
      });
    }
    case "cp_delete_all":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          solution_stale: true,
          project: { ...state.project, control_points: null },
        }),
      );
    case "cp_cleanup_non_adjacent": {
      // Mirrors the backend's CLI-cleanup filter: index distance, plus graph
      // distance over the adjacency of the mock CPs' own pair graph.
      const maxIndex = args.max_index_distance == null ? null : Number(args.max_index_distance);
      const maxGraph = args.max_graph_distance == null ? null : Number(args.max_graph_distance);
      if (maxIndex == null && maxGraph == null) {
        throw new Error("provide at least one of max_index_distance / max_graph_distance");
      }
      const cps = data.state.project.control_points;
      const points = cps && cps.version === 1 ? cps.points : [];
      // Adjacency over the mock CP pairs (co-pointed images are neighbors).
      const adjacency = new Map<number, Set<number>>();
      const link = (i: number, j: number) => {
        if (!adjacency.has(i)) adjacency.set(i, new Set());
        if (!adjacency.has(j)) adjacency.set(j, new Set());
        adjacency.get(i)!.add(j);
        adjacency.get(j)!.add(i);
      };
      for (const point of points) link(point.image_i, point.image_j);
      const graphDist = (from: number, to: number): number => {
        if (from === to) return 0;
        const visited = new Set<number>([from]);
        let frontier = [from];
        let dist = 0;
        while (frontier.length > 0) {
          dist += 1;
          const next: number[] = [];
          for (const node of frontier) {
            for (const neighbor of adjacency.get(node) ?? []) {
              if (neighbor === to) return dist;
              if (!visited.has(neighbor)) {
                visited.add(neighbor);
                next.push(neighbor);
              }
            }
          }
          frontier = next;
        }
        return Number.MAX_SAFE_INTEGER;
      };
      const kept = points.filter((point) => {
        if (maxIndex != null && Math.abs(point.image_i - point.image_j) > maxIndex) return false;
        if (maxGraph != null && graphDist(point.image_i, point.image_j) > maxGraph) return false;
        return true;
      });
      const removed = points.length - kept.length;
      return {
        removed,
        before: points.length,
        after: kept.length,
        auto_before: points.length,
        auto_after: kept.length,
        state: updateProjectState(data, (state) =>
          markDirty({
            ...state,
            solution_stale: true,
            project: {
              ...state.project,
              control_points: kept.length > 0 ? { version: 1, points: kept } : null,
            },
          }),
        ),
      };
    }
    case "optimizer_run": {
      // Thin-wrapper semantics: the solve persists a fresh solution, so the
      // staleness flag clears and the reported mean error tracks the mock CPs.
      updateProjectState(data, (state) => {
        const cps = state.project.control_points;
        const errors =
          cps && cps.version === 1
            ? cps.points.map((point) =>
                mockCpErrorPx(point as { point_i: [number, number]; point_j: [number, number] }),
              )
            : [];
        const mean = errors.length > 0 ? errors.reduce((a, b) => a + b, 0) / errors.length : 0.4;
        const solution = state.project.camera_solution;
        return markDirty({
          ...state,
          solution_stale: false,
          project: {
            ...state.project,
            camera_solution: solution
              ? { ...solution, mean_reprojection_error_px: Math.round(mean * 100) / 100 }
              : solution,
          },
        });
      });
      const synthetic = createSyntheticJob("optimize", data.jobs);
      data.jobs = [synthetic, ...data.jobs];
      data.jobDetails[synthetic.id] = {
        job: synthetic,
        logs: [
          {
            ts: synthetic.started_at,
            level: "info",
            message: "Optimizer run queued (browser-mock)",
          },
        ],
        result_json: JSON.stringify(PROFILE_JOB_RESULT),
      };
      return synthetic.id;
    }
    case "settings_set_restore_last_session":
      return updateProjectState(data, (state) => ({
        ...state,
        session_restore_enabled: Boolean(args.enabled),
      }));
    case "settings_set_preferences":
      data.state = {
        ...data.state,
        preferences: clone(args.preferences as ProjectStateResponse["preferences"]),
      };
      return {
        preferences: clone(data.state.preferences),
        preferences_sources: clone(data.state.preferences_sources ?? {}),
        managed_defaults_path: data.state.managed_defaults_path ?? null,
        managed_defaults_warnings: clone(data.state.managed_defaults_warnings ?? []),
      };
    case "project_undo":
    case "project_redo": {
      // Honest undo/redo semantics matching the backend: undo pops the stack
      // (undo_len decrements) instead of the old markDirty default that
      // INCREMENTED undo_len and set dirty=true, hiding undo regressions.
      const isUndo = cmd === "project_undo";
      const undoLen = data.state.undo.undo_len;
      const redoLen = data.state.undo.redo_len;
      if (isUndo && undoLen <= 1) {
        throw new Error("nothing to undo");
      }
      if (!isUndo && redoLen <= 0) {
        throw new Error("nothing to redo");
      }
      data.state = {
        ...data.state,
        dirty: isUndo ? data.state.dirty : true,
        undo: {
          ...data.state.undo,
          undo_len: isUndo ? undoLen - 1 : undoLen + 1,
          redo_len: isUndo ? redoLen + 1 : redoLen - 1,
        },
      };
      return clone(data.state);
    }
    default:
      if (cmd.startsWith("project_")) {
        data.state = markDirty(data.state);
        return clone(data.state);
      }
      return undefined;
  }
}

function handleEditorMutation(
  cmd: string,
  args: Record<string, unknown>,
  data: MutableProfileData,
) {
  switch (cmd) {
    case "editor_set_output_size": {
      const width = Math.round(Number(args.width ?? 0));
      const height = Math.round(Number(args.height ?? 0));
      if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
        throw new Error("width/height must be non-zero");
      }
      return updateProjectState(data, (state) => {
        const editor = state.project.editor;
        const old = editor.crop_rect;
        const baseW = Math.max(1, editor.output_width);
        const baseH = Math.max(1, editor.output_height);
        const cropped = args.cropped === true && !!old && old.width > 0 && old.height > 0;
        const newW = Math.min(
          16384,
          Math.max(1, Math.round(cropped ? (width * baseW) / old!.width : width)),
        );
        const newH = Math.min(
          16384,
          Math.max(1, Math.round(cropped ? (height * baseH) / old!.height : height)),
        );
        const crop = old
          ? (() => {
              const x = Math.round((old.x * newW) / baseW);
              const y = Math.round((old.y * newH) / baseH);
              const w = cropped
                ? width * baseW > 16384 * old.width
                  ? Math.max(1, Math.round((old.width * newW) / baseW))
                  : Math.min(width, newW)
                : Math.round(((old.x + old.width) * newW) / baseW) - x;
              const h = cropped
                ? height * baseH > 16384 * old.height
                  ? Math.max(1, Math.round((old.height * newH) / baseH))
                  : Math.min(height, newH)
                : Math.round(((old.y + old.height) * newH) / baseH) - y;
              return w > 0 && h > 0
                ? { x: Math.min(x, newW - w), y: Math.min(y, newH - h), width: w, height: h }
                : null;
            })()
          : null;
        return markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...editor,
              output_width: newW,
              output_height: newH,
              crop_rect: crop,
            },
          },
        });
      });
    }
    case "editor_set_detail_viewer":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor_ui: {
              ...state.project.editor_ui,
              detail_viewer: {
                ...state.project.editor_ui.detail_viewer,
                mode:
                  (args.mode as "zoom" | "perspective" | null) ??
                  state.project.editor_ui.detail_viewer.mode,
                zoom:
                  args.zoom == null
                    ? state.project.editor_ui.detail_viewer.zoom
                    : Number(args.zoom),
                source_image_id:
                  args.source_image_id === undefined
                    ? state.project.editor_ui.detail_viewer.source_image_id
                    : (args.source_image_id as number | null),
              },
            },
          },
        }),
      );
    case "editor_set_post_process_preview_mode":
      return updateProjectState(data, (state) => ({
        ...state,
        editor_preview_mode:
          (args.preview_mode as ProjectStateResponse["editor_preview_mode"] | undefined) ??
          state.editor_preview_mode,
        project: {
          ...state.project,
          editor_ui: {
            ...state.project.editor_ui,
            post_process: {
              ...(state.project.editor_ui.post_process ?? {}),
              preview_mode:
                (args.preview_mode as "display_referred" | "true_hdr" | undefined) ??
                state.project.editor_ui.post_process?.preview_mode,
            },
          },
        },
      }));
    case "editor_set_overlays":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor_ui: {
              ...state.project.editor_ui,
              overlays: {
                ...state.project.editor_ui.overlays,
                ...args,
              },
            },
          },
        }),
      );
    case "editor_reset_crop":
      // Mirror the backend: clears editor.crop_rect and returns the full
      // project state (a missing handler made the panel apply `null` and
      // blank the whole harness session).
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: { ...state.project, editor: { ...state.project.editor, crop_rect: null } },
        }),
      );
    case "editor_set_crop_rect":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              crop_rect: clone(args as ProjectStateResponse["project"]["editor"]["crop_rect"]),
            },
          },
        }),
      );
    case "editor_set_rotation":
      // The backend command takes `yaw_deg`/`pitch_deg`/`roll_deg`; the
      // historical `global_*_deg` names matched no caller, so the mock
      // silently ignored every rotation change.
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              global_yaw_deg:
                args.yaw_deg == null ? state.project.editor.global_yaw_deg : Number(args.yaw_deg),
              global_pitch_deg:
                args.pitch_deg == null
                  ? state.project.editor.global_pitch_deg
                  : Number(args.pitch_deg),
              global_roll_deg:
                args.roll_deg == null
                  ? state.project.editor.global_roll_deg
                  : Number(args.roll_deg),
            },
          },
        }),
      );
    case "editor_set_view_offset":
      return updateProjectState(data, (state) =>
        markDirty({
          ...state,
          project: {
            ...state.project,
            editor: {
              ...state.project.editor,
              view_offset_u:
                args.view_offset_u == null
                  ? state.project.editor.view_offset_u
                  : Number(args.view_offset_u),
              view_offset_v:
                args.view_offset_v == null
                  ? state.project.editor.view_offset_v
                  : Number(args.view_offset_v),
            },
          },
        }),
      );
    default:
      if (cmd.startsWith("editor_")) {
        return updateProjectState(data, (state) => markDirty(state));
      }
      return undefined;
  }
}

function handleMaskMutation(cmd: string, args: Record<string, unknown>, data: MutableProfileData) {
  switch (cmd) {
    case "load_image_preview":
      return createLoadImagePreviewResponse(String(args.path ?? ""));
    case "load_image_preview_by_id": {
      const id = Number(args.image_id ?? 0);
      return {
        png_base64: createMockThumbPngBase64(id, false),
        original_width: 8192,
        original_height: 5464,
        preview_width: 96,
        preview_height: 64,
      };
    }
    case "image_render_warped_thumb": {
      // The real backend falls back to a lens-assumption pose pre-align
      // (identity + lens-group params), so the mock mirrors that: a warped
      // thumb when a solution exists, a lens-assumption thumb otherwise.
      const id = Number(args.image_id ?? 0);
      const warped = !!data.state.project.camera_solution;
      return {
        png_base64: createMockThumbPngBase64(id, warped),
        original_width: 96,
        original_height: 76,
        preview_width: 96,
        preview_height: 76,
      };
    }
    case "mask_get_overlay":
      return createMaskOverlayResponseFor(data, args);
    case "mask_suggest_deghost_exclude_get_overlay":
    case "mask_suggest_semantic_get_overlay":
      return {
        ...createMaskOverlayResponse(),
        mask_present: true,
      };
    case "mask_suggest_semantic_plugin_ids":
      return ["semantic:empty-v1"];
    case "mask_draw_brush_stroke": {
      // Record the stroke's dabs so a following `mask_save_png` synthesizes a
      // raster that actually contains the painted pixels (like the backend).
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      const dabs = Array.isArray(args.dabs) ? (args.dabs as MockMaskDab[]) : [];
      for (const dab of dabs) {
        mask.dabs.push({
          x: Number(dab.x ?? 0),
          y: Number(dab.y ?? 0),
          radius: Number(args.radius ?? 0),
          channel: Number(args.channel ?? 0),
          value: Number(args.value ?? 255),
          hardness: Number(args.hardness ?? 1),
        });
      }
      break;
    }
    case "mask_fill": {
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      mask.fills.push({
        channel: Number(args.channel ?? 0),
        value: Number(args.value ?? 255),
      });
      break;
    }
    case "mask_clear": {
      const mask = mockMaskStateFor(data, Number(args.image_id ?? 0));
      mask.dabs = [];
      mask.fills = [];
      mask.loadedPngBase64 = null;
      break;
    }
    case "mask_load_png": {
      const imageId = Number(args.image_id ?? 0);
      const path = String(args.path ?? "");
      // The picked path's content comes from the fake file store (e2e scripts
      // it via window.__AURASTITCH_MOCK_DIALOGS__.setFile); a store miss falls
      // back to a deterministic stand-in so the flow stays exercisable.
      const content =
        data.dialogs.files.get(path) ?? createLoadImagePreviewResponse(path).png_base64;
      mockMaskStateFor(data, imageId).loadedPngBase64 = content;
      data.dialogs.loadedMasks.push({ image_id: imageId, path });
      break;
    }
    case "mask_save_png": {
      const imageId = Number(args.image_id ?? 0);
      const outPath = String(args.out_path ?? "");
      // Mirror the backend writing the sidecar: the synthesized raster lands
      // in the fake file store (so a later Load of the same path round-trips)
      // and in the e2e capture for pixel-level assertions.
      const pngBase64 = createMockMaskPngBase64(data, imageId);
      data.dialogs.files.set(outPath, pngBase64);
      data.dialogs.savedMasks.push({ image_id: imageId, out_path: outPath, png_base64: pngBase64 });
      break;
    }
    default:
      if (cmd.startsWith("mask_")) {
        return updateProjectState(data, (state) => markDirty(state));
      }
      return undefined;
  }
  return updateProjectState(data, (state) => markDirty(state));
}

function handleBatchMutation(cmd: string, args: Record<string, unknown>, data: MutableProfileData) {
  // Queue ops address lists via state_path; batch_list_get uses path.
  const statePath = String(args.state_path ?? args.path ?? PROFILE_BATCH_PATH);
  const detail = data.batchLists[statePath];
  const queueStatus = data.queueStatusByPath[statePath];

  switch (cmd) {
    case "batch_list_get":
      return clone(detail);
    case "batch_list_create": {
      const path = String(args.path ?? `/profile/batch/profile-${Date.now()}.batch.json`);
      const created = clone(data.batchLists[PROFILE_BATCH_PATH]);
      created.path = path;
      data.batchLists[path] = created;
      data.queueStatusByPath[path] = {
        state_path: path,
        running: false,
        paused: false,
        cancel_requested: false,
        job_id: null,
      };
      return clone(created);
    }
    // "Save and send to Batch Stitcher": append the project as one
    // pending job (create the list when missing), mirroring the backend
    // command's de-duplication.
    case "batch_list_add_project_job": {
      const path = String(args.state_path ?? PROFILE_BATCH_PATH);
      const projectPath = String(args.project_path ?? PROFILE_PROJECT_PATH);
      const outputDir = String(args.output_dir ?? "/profile/batch/out");
      const job: BatchListJob = {
        id: `mock-job-${(data.batchLists[path]?.jobs.length ?? 0) + 1}-${projectPath.split("/").pop()}`,
        name: args.name == null ? "" : String(args.name),
        project_path: projectPath,
        output_dir: outputDir,
        status: "pending",
        attempts: 0,
        last_error: null,
        started_at: null,
        finished_at: null,
      };
      const existing = data.batchLists[path];
      if (existing && existing.jobs.some((candidate) => candidate.project_path === projectPath)) {
        throw new Error("this project is already queued in the batch list");
      }
      const detail: BatchListDetail = existing
        ? {
            ...clone(existing),
            jobs: [...existing.jobs, job],
          }
        : {
            path,
            total_jobs: 1,
            pending_jobs: 1,
            running_jobs: 0,
            done_jobs: 0,
            failed_jobs: 0,
            recovery_note: null,
            jobs: [job],
          };
      detail.total_jobs = detail.jobs.length;
      detail.pending_jobs = detail.jobs.filter(
        (candidate) => candidate.status === "pending",
      ).length;
      detail.running_jobs = detail.jobs.filter(
        (candidate) => candidate.status === "running",
      ).length;
      detail.done_jobs = detail.jobs.filter((candidate) => candidate.status === "done").length;
      detail.failed_jobs = detail.jobs.filter((candidate) => candidate.status === "failed").length;
      data.batchLists[path] = detail;
      if (!data.queueStatusByPath[path]) {
        data.queueStatusByPath[path] = {
          state_path: path,
          running: false,
          paused: false,
          cancel_requested: false,
          job_id: null,
        };
      }
      return clone(detail);
    }
    case "batch_list_combine": {
      const into = String(args.into ?? statePath);
      const next = clone(detail ?? data.batchLists[PROFILE_BATCH_PATH]);
      next.path = into;
      data.batchLists[into] = next;
      return {
        into,
        mode: String(args.mode ?? "append"),
        policy: args.policy == null ? null : String(args.policy),
        steps: ((args.from_paths as string[]) ?? []).map((from) => ({ from })),
        detail: clone(next),
      };
    }
    case "batch_lock_info":
      return {
        version: 1,
        lock_path: `${statePath}.lock`,
        owner: "browser-mock",
        modified_at: new Date().toISOString(),
        timeout_ms: 30000,
        stale_after_ms: 60000,
      };
    case "batch_queue_status":
      return clone(queueStatus);
    case "batch_job_read_log":
      return "[09:12:10] queued in profile harness\n[09:12:14] preparing assets\n[09:12:21] blending tiles";
    case "batch_job_read_report_json":
      return JSON.stringify({ summary: "Profile harness batch report" }, null, 2);
    case "batch_job_read_run_report_json":
      return JSON.stringify(
        {
          output_path: "/profile/batch/out-04/pano.jpg",
          output_dir: "/profile/batch/out-04",
          run_report: {
            gpu: { warp_sampling: { used: true, selected_device_name: "Apple M3 Max" } },
          },
        },
        null,
        2,
      );
    case "batch_queue_start":
      data.queueStatusByPath[statePath] = {
        ...queueStatus,
        running: true,
        paused: false,
      };
      return `queue-${Date.now()}`;
    case "batch_queue_pause":
      // Real backend: `running` is registry membership (true until the queue
      // job ends); pause only sets the flag. The surface's Stop-from-paused
      // path depends on running staying true.
      data.queueStatusByPath[statePath] = { ...queueStatus, running: true, paused: true };
      return null;
    case "batch_queue_resume":
      data.queueStatusByPath[statePath] = { ...queueStatus, running: true, paused: false };
      return null;
    case "batch_queue_cancel":
      data.queueStatusByPath[statePath] = {
        ...queueStatus,
        running: false,
        cancel_requested: true,
      };
      return null;
    case "batch_job_retry":
    case "batch_job_cancel":
      if (!detail) return null;
      data.batchLists[statePath] = {
        ...detail,
        jobs: detail.jobs.map((job) =>
          job.id === String(args.job_id)
            ? {
                ...job,
                status: cmd === "batch_job_retry" ? "pending" : "failed",
              }
            : job,
        ),
      };
      return clone(data.batchLists[statePath]);
    default:
      if (cmd.startsWith("batch_")) {
        console.warn(`[browser-mock] returning canned batch data for unimplemented command ${cmd}`);
        return detail ? clone(detail) : null;
      }
      return undefined;
  }
}

export function installBrowserMockRuntime(searchParams: URLSearchParams) {
  const scenario: ProfileScenario = "large-project";
  const selectedTab = normalizeTab(searchParams.get("tab"));
  const glParityFixture = readGlParityFixture(searchParams);
  // Seed: `&planar-suggest=1` makes the mock's align
  // job result carry the backend's structured PlanarMosaic suggestion (a
  // poor rotation-only solve), so the shell banner e2e can drive the real
  // condition deterministically.
  const planarSuggestSeed = searchParams.get("planar-suggest") === "1";
  const data = createProfileData();
  let dialogSaveCounter = 0;

  if (glParityFixture) {
    // Replace the synthetic project wholesale — images, camera
    // solution, editor state and photometrics come from the generator so the
    // PE renders exactly the fixture scene the engine frames were rendered
    // from. Everything else (preferences, jobs, dialogs) keeps the defaults.
    data.state = {
      ...data.state,
      project: glParityFixture.project as unknown as ProjectStateResponse["project"],
      project_path: `/profile/gl-parity/${glParityFixture.caseName}.aurastitch.json`,
      dirty: false,
      editor_preview_mode: "display_referred",
      solution_stale: false,
    };
  }

  installStorageSeed(selectedTab, data.state);
  mockWindows("main");
  mockConvertFileSrc(inferMockOsName());
  mockIPC(
    (cmd, rawArgs) => {
      const args = (rawArgs ?? {}) as Record<string, unknown>;

      if (glParityFixture) {
        // Fixture-scoped overrides ahead of the canned handlers: the texture
        // seam serves the real generator PNGs (the renderer's principal points
        // need the true 512×256 source size) and the read serves the
        // engine's solved gains through the production shape.
        if (cmd === "load_image_preview_by_id") {
          const id = Number(args.image_id ?? 0);
          const image = glParityFixture.images.find((candidate) => candidate.id === id);
          if (!image) throw new Error(`gl-parity fixture: no image ${id}`);
          return {
            png_base64: image.pngBase64,
            original_width: image.width,
            original_height: image.height,
            preview_width: image.width,
            preview_height: image.height,
          };
        }
        if (cmd === "editor_get_render_extras") {
          return { gains: glParityFixture.gains, seam: null };
        }
      }

      switch (cmd) {
        case "app_get_launch_context":
          return clone(DEFAULT_LAUNCH_CONTEXT);
        case "settings_get":
          return {
            preferences: clone(data.state.preferences),
            preferences_sources: clone(data.state.preferences_sources ?? {}),
            managed_defaults_path: data.state.managed_defaults_path ?? null,
            managed_defaults_warnings: clone(data.state.managed_defaults_warnings ?? []),
          };
        case "settings_list_gpu_devices":
          return clone(DEFAULT_GPU_DEVICES);
        case "settings_get_monitor_preview_status":
          return clone(DEFAULT_MONITOR_STATUS);
        case "image_dimensions": {
          const path = String(args.path ?? "");
          const match = path.match(/capture-(\d+)/);
          const index = Number(match?.[1] ?? "1");
          return {
            width: 8192,
            height: index % 3 === 0 ? 5464 : 4096,
          };
        }
        case "image_embedded_metadata_summary":
          return {
            format: "jpeg",
            image_width: 8192,
            image_height: 4096,
            photosphere_equirect: true,
            gps: null,
            heading_deg: 0,
            pitch_deg: 0,
            roll_deg: 0,
          };
        case "editor_render_preview":
          return {
            png_base64: PROFILE_PREVIEW_PNG_BASE64,
            width: 2048,
            height: 1024,
            warnings: [],
          };
        case "detail_view_render":
          // Synthetic detail sample (512² patch) for the Detail Viewer
          // window in the browser harness; the desktop command renders the
          // real 1:1 crop.
          return {
            png_base64: createMockDetailPngBase64(),
            width: 512,
            height: 512,
          };
        case "detail_view_save_snapshot": {
          // The harness has no pipeline render: hand back the same synthetic
          // patch dimensions and echo the (dialog-provided) path so the save
          // flow stays exercisable.
          const outPath = String(args.out_path ?? "/profile/out/detail-snapshot.png");
          dialogSaveCounter += 1;
          return { width: 512, height: 512, path: outPath };
        }
        case "sample_pixel_color": {
          // Deterministic synthetic sample (a mid-orange) so the Color sampler
          // readout is exercisable in the browser harness; the desktop command
          // renders the 9px linear window through the pipeline.
          const u = Number(args.u ?? 0.5);
          const v = Number(args.v ?? 0.5);
          const r8 = Math.round(u * 255);
          const g8 = 128;
          const b8 = Math.round((1 - v) * 255);
          return {
            rgb8: [r8, g8, b8],
            rgb_f32: [r8 / 255, g8 / 255, b8 / 255],
            u,
            v,
            x_base: Math.round(u * 4000),
            y_base: Math.round(v * 2000),
            preview_mode:
              data.state.editor_preview_mode === "true_hdr" ? "true_hdr" : "display_referred",
          };
        }
        case "editor_get_render_extras":
          // Read: no solved gains in the mock (the renderer falls back to
          // project overrides, else 1). A small synthetic SeamMap label map
          // (two halves) exercises the seams-mode GL boundary rendering in the
          // browser harness; the real desktop run publishes the pipeline's map.
          return {
            gains: null,
            seam: {
              width: 64,
              height: 32,
              labels: Array.from({ length: 64 * 32 }, (_, i) => (i % 64 < 32 ? 1 : 2)),
            },
          };
        case "lens_profiles_get_status":
          return {
            profiles: [],
            lens_groups: [],
          };
        case "project_get":
          return clone(data.state);
        case "project_save": {
          const path = args.path == null ? null : String(args.path);
          data.state = {
            ...data.state,
            dirty: false,
            undo: {
              ...data.state.undo,
              can_undo: data.state.undo?.can_undo ?? false,
              undo_len: data.state.undo?.undo_len ?? 0,
            },
            project_path: path ?? data.state.project_path,
          };
          return clone(data.state);
        }
        case "jobs_list":
          return clone(advanceMockJobs(data.jobs, data));
        case "job_get": {
          const detail = data.jobDetails[String(args.job_id)];
          if (!detail) return null;
          const [advanced] = advanceMockJobs([detail.job], data);
          return clone({ ...detail, job: advanced });
        }
        case "recipes_list_builtin":
          return clone(data.recipes);
        case "project_list_recovery_points":
          return [];
        case "cache_stats":
          return {
            cache_dir: "/profile/cache",
            total_bytes: 2147483648,
            bytes_by_namespace: {
              preview: 734003200,
              render: 939524096,
              masks: 474480640,
            },
          };
        case "app_register_session_target":
        case "app_unregister_session_target":
        case "app_open_path_in_new_window":
        case "app_get_recent_files":
        case "open_path":
        case "open_containing_folder":
        case "external_tools_open_path":
          return cmd === "app_get_recent_files"
            ? [
                { path: PROFILE_PROJECT_PATH, kind: "project" },
                { path: "/profile/viewer/pano-equirect.jpg", kind: "viewer" },
              ]
            : null;
        case "external_tools_get_config":
          return {
            config_path: "/profile/config/external_tools.json",
            data: {
              version: 1,
              editors: [
                {
                  id: "ps",
                  name: "Photoshop",
                  executable: "/Applications/Adobe Photoshop 2025.app",
                  args: ["{path}"],
                },
                {
                  id: "affinity",
                  name: "Affinity Photo",
                  executable: "/Applications/Affinity Photo 2.app",
                  args: ["{path}"],
                },
              ],
              presets: [
                {
                  id: "layers-review",
                  name: "Layers Review",
                  editor_id: "ps",
                  out_dir: "/profile/roundtrip/layers-review",
                  open: "manifest",
                  kind: {
                    type: "layers",
                    downscale: 2,
                    format: "tiff",
                    layers_mode: "rgba",
                    include_masks: true,
                    include_seam: true,
                    compression: "lzw",
                    bigtiff: "auto",
                    photoshop_bridge: true,
                  },
                },
              ],
            },
          };
        case "external_tools_save_config":
          return {
            config_path: "/profile/config/external_tools.json",
            data: clone(args.config),
          };
        case "roundtrip_reimport_handoff":
        case "roundtrip_reimport_layers":
          return {
            changed: ["patches", "masks"],
            preview_only: Boolean(args.dry_run),
            summary: "Profile harness reimport report",
          };
        case "roundtrip_layers_bridge_photoshop":
          return {
            out: args.out_path ?? "/profile/roundtrip/photoshop_import.jsx",
          };
        case "help_get_page":
          return createHelpPage(String(args.doc_path ?? "docs/browser-mock.md"));
        case "help_get_asset_base64":
          return {
            asset_path: String(args.asset_path ?? "docs/assets/browser-mock.png"),
            mime: "image/png",
            base64: PROFILE_PREVIEW_PNG_BASE64,
          };
        case "open_external":
          return null;
        case "app_plan_open_paths":
          return createOpenPathPlan(((args.paths as string[]) ?? []).filter(Boolean));
        case "hooks_status":
          return {
            runtime_enabled: true,
            acknowledged_risks: true,
            allow_user_config: true,
            allow_project_config: true,
            user: {
              path: "/profile/config/hooks.json",
              exists: true,
              enabled: true,
              pre_hooks: 2,
              post_hooks: 1,
              error: null,
            },
            project: {
              path: "/profile/project/hooks.json",
              exists: true,
              enabled: true,
              pre_hooks: 1,
              post_hooks: 1,
              error: null,
            },
          };
        case "hooks_validate_config":
          return {
            path: args.path,
            valid: true,
            issues: [],
          };
        case "hooks_preview_test":
          return {
            stage: args.stage,
            hooks: [
              { id: "preflight", command: "echo preflight", enabled: true },
              { id: "archive", command: "echo archive", enabled: true },
            ],
          };
        case "job_start_hooks_test":
          return `hooks-${Date.now()}`;
        case "plugins_inventory":
          return {
            items: [
              {
                kind: "blend",
                id: "blend:smart-seam-v1",
                available: true,
                status: "ok",
                message: "Pinned to verified binary",
                deterministic_ready: true,
                selected_by_project: false,
                capabilities: ["multiband", "seam-cost"],
                tool_ids: ["smartblend"],
                tool_statuses: [
                  {
                    tool_id: "smartblend",
                    configured: true,
                    executable: "/usr/local/bin/smartblend",
                    executable_exists: true,
                    pinned_version: "1.2.0",
                    version_args: ["--version"],
                    reported_version: "1.2.0",
                    verified: true,
                    message: null,
                  },
                ],
              },
              {
                kind: "cpgen",
                id: "cpgen:external-json-v1",
                available: true,
                status: "ok",
                message: "Stable external CP generator",
                deterministic_ready: true,
                selected_by_project: true,
                capabilities: ["json"],
                tool_ids: ["cpgen-cli"],
                tool_statuses: [
                  {
                    tool_id: "cpgen-cli",
                    configured: true,
                    executable: "/usr/local/bin/cpgen-cli",
                    executable_exists: true,
                    pinned_version: "0.9.4",
                    version_args: ["--version"],
                    reported_version: "0.9.4",
                    verified: true,
                    message: null,
                  },
                ],
              },
            ],
          };
        case "adapters_status":
        case "adapters_save_project_config":
          return {
            user_config_path: "/profile/config/adapters.json",
            project_config_path: "/profile/project/adapters.json",
            project_config: clone(
              (args.config as Record<string, unknown>) ?? {
                version: 1,
                allow_nondeterministic: false,
                tools: {
                  smartblend: {
                    executable: "/usr/local/bin/smartblend",
                    pinned_version: "1.2.0",
                    version_args: ["--version"],
                  },
                  "cpgen-cli": {
                    executable: "/usr/local/bin/cpgen-cli",
                    pinned_version: "0.9.4",
                    version_args: ["--version"],
                  },
                },
              },
            ),
            effective_config: clone(
              (args.config as Record<string, unknown>) ?? {
                version: 1,
                allow_nondeterministic: false,
                tools: {
                  smartblend: {
                    executable: "/usr/local/bin/smartblend",
                    pinned_version: "1.2.0",
                    version_args: ["--version"],
                  },
                  "cpgen-cli": {
                    executable: "/usr/local/bin/cpgen-cli",
                    pinned_version: "0.9.4",
                    version_args: ["--version"],
                  },
                },
              },
            ),
          };
        case "plugins_export_inventory_snapshot":
          return {
            out_path: args.out_path,
          };
        case "dialog_open_folder":
          data.dialogs.calls.push({ command: cmd, args });
          return "/profile/roundtrip/layers";
        case "dialog_open_files": {
          data.dialogs.calls.push({ command: cmd, args });
          // Scriptable fake (window.__AURASTITCH_MOCK_DIALOGS__): a preset result
          // (array, or null = scripted cancel) is consumed once; without one the
          // canned synthetic file keeps the picker-driven flows (metadata fix
          // path, imports) exercisable in the browser harness.
          const nextOpen = data.dialogs.nextOpen;
          data.dialogs.nextOpen = undefined;
          if (nextOpen !== undefined) return nextOpen;
          return ["/profile/out/pano-final.png"];
        }
        case "dialog_save_file": {
          data.dialogs.calls.push({ command: cmd, args });
          // One-shot scripted result first (null = cancel); otherwise a
          // deterministic synthetic path so save flows (batch queues, manifests,
          // exports) stay exercisable in the browser.
          const nextSave = data.dialogs.nextSave;
          data.dialogs.nextSave = undefined;
          if (nextSave !== undefined) return nextSave;
          dialogSaveCounter += 1;
          const defaultPath = args.default_path == null ? "" : String(args.default_path);
          const dir = defaultPath.includes("/")
            ? defaultPath.slice(0, defaultPath.lastIndexOf("/"))
            : "/profile/batch";
          const filters = Array.isArray(args.filters)
            ? (args.filters as { extensions?: string[] }[])
            : [];
          const extension = filters[0]?.extensions?.[0] ?? "json";
          return `${dir}/saved-${dialogSaveCounter}.${extension}`;
        }
        case "read_text_file":
          return '{\n  "profile_harness": true,\n  "note": "Synthetic file contents for diagnostics preview"\n}';
        case "cache_prune":
          return {
            cache_dir: "/profile/cache",
            total_bytes: 1610612736,
            bytes_by_namespace: {
              preview: 536870912,
              render: 751619276,
              masks: 322122548,
            },
          };
        case "cache_repair":
          return {
            report: { corrupt: [], missing_meta: 0 },
            recomputed_preview: true,
          };
        case "metadata_fix_preview":
        case "metadata_fix_apply":
          return createMetadataFixPreview(String(args.path ?? ""), args);
        case "cp_assistant_analyze":
          return createControlPointAssistantReport(data.state);
        case "load_image_preview":
        case "mask_get_overlay":
        case "mask_suggest_deghost_exclude_get_overlay":
        case "mask_suggest_semantic_get_overlay":
        case "mask_suggest_semantic_plugin_ids":
          break;
        case "project_estimate_response_curve":
          return createResponseCurveEstimate(data.state, String(args.bracket_id ?? ""));
        case "vignetting_get_preview":
          // A synthetic vignetting-curve plot (black grid, yellow
          // curve) matching the panel's plot style — the desktop command renders
          // the real fitted curve from the lens group's vignetting params.
          return {
            png_base64: createVignettingCurvePngBase64(),
          };
        case "calibration_solve_lens_group":
          return {
            analysis: {
              recommendation: {
                status: "ok",
                message: "Profile harness synthetic calibration preview.",
              },
              metrics: {
                mean_reprojection_error_px: 0.82,
                rms_reprojection_error_px: 1.04,
                coverage: { min: 0.68, mean: 0.9 },
              },
            },
            before_params: { fx: 1900, fy: 1900, k1: -0.02 },
            profile_preview: {
              id: "calib-preview",
              name: `Preview ${String(args.lens_group_id ?? "lens-group")}`,
              source: "browser-mock",
              kind: "opencv_fisheye",
              params: { fx: 1912, fy: 1910, k1: -0.018, k2: 0.001 },
            },
          };
        case "calibration_save_profile": {
          const profileId = `profile-${(data.state.project.lens_profiles?.length ?? 0) + 1}`;
          data.state = markDirty({
            ...data.state,
            project: {
              ...data.state.project,
              lens_profiles: [
                ...(data.state.project.lens_profiles ?? []),
                {
                  id: profileId,
                  name: String(args.name ?? "Calibrated profile"),
                  source: "browser-mock",
                  kind: "opencv_fisheye",
                  params: { fx: 1912, fy: 1910, k1: -0.018, k2: 0.001 },
                },
              ],
            },
          });
          return {
            state: clone(data.state),
            profile_id: profileId,
          };
        }
        case "project_append_project":
          data.state = markDirty(data.state);
          return {
            report: { appended: 6, source_path: args.path ?? "/profile/append.aurastitch.json" },
            state: clone(data.state),
          };
        case "project_apply_recipe_file":
        case "project_apply_builtin_recipe":
          data.state = markDirty(data.state);
          return {
            recipe_id:
              cmd === "project_apply_recipe_file"
                ? String(args.recipe_path ?? "recipe-file")
                : String(args.recipe_id ?? "builtin"),
            changed: ["photometric", "output"],
            state: clone(data.state),
          };
        case "project_get_source_pixel":
          return [768, 512];
        case "project_detail_to_base_coord":
          return [Number(args.x ?? 0), Number(args.y ?? 0)];
        case "project_get_wdir_at_uv":
          return [0, 0, 1];
        case "project_wdir_to_yaw_pitch":
          return [0, 0];
        case "project_lens_profile_apply_to_lens_group": {
          // Approximate the backend apply: bind the picked profile to the group
          // and return the full project state (the panel applies it wholesale;
          // a missing handler used to blank the harness session).
          const lensGroupId = String(args.lens_group_id ?? "");
          const profileId = String(args.profile_id ?? "");
          return updateProjectState(data, (state) =>
            markDirty({
              ...state,
              project: {
                ...state.project,
                lens_profile_bindings: {
                  ...state.project.lens_profile_bindings,
                  [lensGroupId]: { profile_id: profileId, locked: Boolean(args.locked) },
                },
              },
            }),
          );
        }
        case "project_lens_db_auto_match":
          return createLensDbAutoMatchResponse();
        case "project_lens_db_prepare_save":
          return {
            global_db_path: "/profile/config/lens-db.json",
            preview: {
              target: {
                mode: "create_variant",
                entry_stable_id: "sony-fe-24-70-f28-gm2",
                variant_stable_id: "24mm-browser-mock",
              },
              diffs: [{ field_path: "variants[24mm].k1", before: -0.02, after: -0.018 }],
              compatibility: {
                matching_project_ids: [PROFILE_PROJECT_PATH],
                matching_lens_group_ids: ["lens-group-0"],
                matching_image_ids: [0, 12, 24],
              },
              will_create_backup: true,
              backup_id: "backup-001",
            },
          };
        case "project_lens_db_commit_save":
          return {
            global_db_path: "/profile/config/lens-db.json",
            backups: 1,
          };
        case "lens_db_list":
          return {
            global_db_path: "/profile/config/lens-db.json",
            entries: clone(data.lensDb.entries),
            backups: data.lensDb.backups,
          };
        case "lens_db_add_entry": {
          let suffix = data.lensDb.entries.length + 1;
          let stableId = `new-lens-${suffix}`;
          while (data.lensDb.entries.some((entry) => entry.stable_id === stableId)) {
            suffix += 1;
            stableId = `new-lens-${suffix}`;
          }
          data.lensDb.entries = [
            ...data.lensDb.entries,
            {
              stable_id: stableId,
              display_name: `New lens ${suffix}`,
              camera_make: null,
              camera_model: "Unknown camera",
              lens_model: "Unknown lens",
              variants: [
                {
                  stable_id: "default",
                  label: null,
                  key: { focal_length_mm: null },
                  params: {
                    fx: 3200,
                    fy: 3200,
                    cx: 2047.5,
                    cy: 1365.5,
                    k1: 0,
                    k2: 0,
                    k3: 0,
                    p1: 0,
                    p2: 0,
                  },
                },
              ],
            },
          ];
          return {
            global_db_path: "/profile/config/lens-db.json",
            entry_stable_id: stableId,
            backups: data.lensDb.backups,
          };
        }
        case "lens_db_delete": {
          const deleteId = String(args.entry_stable_id ?? "");
          const entry = data.lensDb.entries.find((candidate) => candidate.stable_id === deleteId);
          if (!entry) throw new Error(`lens DB entry not found: ${deleteId}`);
          data.lensDb.entries = data.lensDb.entries.filter(
            (candidate) => candidate.stable_id !== deleteId,
          );
          data.lensDb.backups += entry.variants.length;
          return {
            global_db_path: "/profile/config/lens-db.json",
            backups: data.lensDb.backups,
          };
        }
        // ---- Camera Database over the camera-sensor store ----
        case "camera_db_list":
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        case "camera_db_add": {
          const make = String(args.make ?? "").trim();
          const model = String(args.model ?? "").trim();
          const diagonal = Number(args.sensor_diagonal_mm ?? 0);
          if (!make || !model) throw new Error("camera make and model are required");
          if (!Number.isFinite(diagonal) || diagonal <= 0) {
            throw new Error("sensor_diagonal_mm must be finite and > 0");
          }
          const base = `${make}:${model}`.toLowerCase().replace(/\s+/g, "-");
          let suffix = data.cameraDb.entries.length + 1;
          let stableId = base;
          while (data.cameraDb.entries.some((entry) => entry.stable_id === stableId)) {
            suffix += 1;
            stableId = `${base}-${suffix}`;
          }
          data.cameraDb.entries = [
            ...data.cameraDb.entries,
            {
              stable_id: stableId,
              make,
              model,
              sensor_diagonal_mm: diagonal,
              origin: "user",
              source: null,
            },
          ];
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        }
        case "camera_db_remove": {
          const removeId = String(args.stable_id ?? "");
          const entry = data.cameraDb.entries.find((candidate) => candidate.stable_id === removeId);
          if (!entry) throw new Error(`camera DB entry not found: ${removeId}`);
          if (entry.origin === "factory") {
            // Mirror the backend: removals only ever touch the user store.
            throw new Error(`camera DB entry not found: ${removeId}`);
          }
          data.cameraDb.entries = data.cameraDb.entries.filter(
            (candidate) => candidate.stable_id !== removeId,
          );
          return {
            global_db_path: "/profile/config/camera_sensor_db.json",
            entries: clone(data.cameraDb.entries),
          };
        }
        case "batch_builder_plan":
          return createBatchBuilderPlan(
            String(args.input_dir ?? "/profile/import"),
            String(args.pattern ?? "*.jpg"),
            Boolean(args.recursive),
            (args.config as Record<string, unknown>) ?? {},
          );
        case "batch_builder_manifest_read":
          return createBatchBuilderPlan("/profile/import", "*.jpg", true, { version: 1 });
        case "batch_builder_manifest_write":
          return null;
        case "batch_builder_create_batch_list":
          return {
            version: 1,
            state_path: String(args.state_path ?? "/profile/generated.batch.json"),
            output_dir: String(args.output_dir ?? "/profile/generated-batch"),
            jobs: 2,
            summary_path: "/profile/generated-batch/summary.json",
          };
        case "project_export_ptgui":
          return String(args.path ?? "/profile/panorama.pts");
        case "project_save_as_template":
          return `/profile/templates/${String(args.name ?? "template")}.json`;
        case "project_reset_alignment": {
          // Mirror the backend: drop the stored solution, keep control points.
          data.state = { ...data.state };
          const project = { ...data.state.project };
          delete (project as Record<string, unknown>).camera_solution;
          data.state = { ...data.state, project: project as typeof data.state.project };
          return clone(data.state);
        }
        case "project_reload_images": {
          // Mirror the backend: drop content hashes (forces re-hash + re-render
          // of previews) and mark dirty. solution_stale flips via derivation.
          data.state = {
            ...data.state,
            dirty: true,
            solution_stale: true,
            project: {
              ...data.state.project,
              images: data.state.project.images.map((image) => ({
                ...image,
                image: {
                  ...image.image,
                  content_hash: null,
                  hash_mtime: null,
                },
              })),
            },
          };
          return clone(data.state);
        }
        case "crash_reports_recent":
          return [];
        case "crash_report_read":
          throw new Error("no such crash report");
        case "updates_check_now":
          // Mirror the real gate: the command refuses while the preference is
          // off; on it reports up-to-date (the mock has no release host).
          if (!data.state.preferences.updates?.auto_check) {
            throw new Error("Automatic updates are disabled — enable them in Preferences first.");
          }
          return "You are up to date (version 0.1.0).";
        case "grid_inspect":
          return {
            has_solution: !!data.state.project.camera_solution,
            rows: [],
          };
        case "project_snap_poses_to_grid":
          // The mock project has no solved poses to snap; the real backend
          // detects the grid, moves poses within tolerance and pushes an undo
          // entry. Mirrors the response envelope.
          return { state: data.state, snapped: 0 };
        case "project_set_stitch_mode": {
          // The PlanarMosaic suggestion's offered
          // action. Mirrors the real command's envelope (full ProjectStateResponse
          // with the flipped mode + dirty flag).
          const raw = String(args.stitch_mode ?? "panorama");
          const mode: StitchMode =
            raw === "planar_mosaic" ||
            raw === "planar-mosaic" ||
            raw === "mosaic" ||
            raw === "collage"
              ? "planar_mosaic"
              : "panorama";
          data.state = {
            ...data.state,
            dirty: true,
            project: { ...data.state.project, stitch_mode: mode },
          };
          return clone(data.state);
        }
        case "job_cancel":
          data.jobs = data.jobs.map((job) =>
            job.id === String(args.job_id)
              ? { ...job, status: "canceled", message: "Canceled from profile harness" }
              : job,
          );
          return null;
        case "job_start_align":
        case "job_start_create":
        case "job_start_snapshot":
        case "job_start_export_bottom_face":
        case "job_start_external_tools_handoff": {
          // Real backend job kinds (src-tauri/src/commands/jobs.rs start_job) so
          // the TS filters (jobKinds.ts, the progress dialog) match.
          const kind = cmd === "job_start_align" ? "align_images" : "create_panorama";
          const synthetic = createSyntheticJob(kind, data.jobs);
          data.jobs = [synthetic, ...data.jobs];
          // The create job's result reports the picked main-output format's
          // extension (the real backend honors it; the mock used to always
          // claim .jpg) and the individual-layers bundle dir when requested
          // (the real backend writes <stem>_layers/ next to the output).
          const resultJson =
            cmd === "job_start_create"
              ? JSON.stringify({
                  ...PROFILE_JOB_RESULT,
                  output_path: `/profile/out/pano-final.${
                    args.format === "jpeg"
                      ? "jpg"
                      : args.format === "tiff"
                        ? "tif"
                        : args.format === "exr"
                          ? "exr"
                          : args.format === "jxl" || args.format === "jxl16"
                            ? "jxl"
                            : args.format === "jp2" ||
                                args.format === "psd" ||
                                args.format === "psb"
                              ? args.format
                              : "png"
                  }`,
                  layers_dir: args.individual_layers ? "/profile/out/pano-final_layers" : null,
                })
              : JSON.stringify({
                  ...PROFILE_JOB_RESULT,
                  // The real align job result carries
                  // the structured PlanarMosaic suggestion + the solve's mean
                  // reprojection error (so the shell never string-matches
                  // run-report warnings).
                  suggest_planar_mosaic: planarSuggestSeed,
                  mean_reprojection_error_px: planarSuggestSeed ? 6.27 : 1.2,
                });
          data.jobDetails[synthetic.id] = {
            job: synthetic,
            logs: [
              { ts: synthetic.started_at, level: "info", message: "Queued from profile harness" },
            ],
            result_json: resultJson,
          };
          return synthetic.id;
        }
        default:
          break;
      }

      const seamMutation = handleSeamConstraintMutation(cmd, args, data);
      if (seamMutation !== undefined) {
        return seamMutation;
      }

      const maskMutation = handleMaskMutation(cmd, args, data);
      if (maskMutation !== undefined) {
        return maskMutation;
      }

      const editorMutation = handleEditorMutation(cmd, args, data);
      if (editorMutation !== undefined) {
        return editorMutation;
      }

      const projectMutation = handleProjectMutation(cmd, args, data);
      if (projectMutation !== undefined) {
        return projectMutation;
      }

      const batchMutation = handleBatchMutation(cmd, args, data);
      if (batchMutation !== undefined) {
        return batchMutation;
      }

      console.warn(`[browser-mock] no mock registered for command ${cmd}`);
      return null;
    },
    { shouldMockEvents: true },
  );

  window.__AURASTITCH_PROFILE__ = {
    scenario,
    selectedTab,
    imageCount: data.state.project.images.length,
    jobCount: data.jobs.length,
  };

  // Scriptable fake file dialogs for e2e: preset the next
  // open/save result and assert on the captured traffic. The fake reads and
  // writes the same dialog state the mockIPC handler consults above, and the
  // mask save/load captures carry the mock's synthesized mask raster so specs
  // can pixel-check what the flow would have written to disk.
  window.__AURASTITCH_MOCK_DIALOGS__ = {
    setNextOpen(paths) {
      data.dialogs.nextOpen = paths;
    },
    setNextSave(path) {
      data.dialogs.nextSave = path;
    },
    setFile(path, pngBase64) {
      data.dialogs.files.set(path, pngBase64);
    },
    get calls() {
      return data.dialogs.calls;
    },
    get savedMasks() {
      return data.dialogs.savedMasks;
    },
    get loadedMasks() {
      return data.dialogs.loadedMasks;
    },
    reset() {
      data.dialogs.nextOpen = undefined;
      data.dialogs.nextSave = undefined;
      data.dialogs.files.clear();
      data.dialogs.calls.length = 0;
      data.dialogs.savedMasks.length = 0;
      data.dialogs.loadedMasks.length = 0;
    },
  };
}
