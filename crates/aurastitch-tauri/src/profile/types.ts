// Types of the browser mock and the window globals it installs.

import type { JobDetail, JobSummary, ProjectStateResponse, RecipeSummary } from "../app/types";
import type { BatchListJobResponse } from "../app/types/project";
import type { UiModeTabId } from "../uiMode";

// Self-contained mock types (the retired batch-center module's aliases were
// re-pointed at the canonical shapes in app/types/project.ts).
export type BatchListJob = BatchListJobResponse;
export type BatchListDetail = import("../app/types/project").BatchListDetailResponse;
type QueueStatus = {
  state_path: string;
  running: boolean;
  paused: boolean;
  cancel_requested: boolean;
  job_id: string | null;
};

export type ProfileScenario = "large-project";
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
export type MockMaskDab = {
  x: number;
  y: number;
  radius: number;
  channel: number;
  value: number;
  hardness: number;
};

/** Per-image mask state the browser-mock tracks so Load/Save/overlay flows
 * have deterministic content (the real raster lives in the Rust backend). */
export type MockMaskState = {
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

export type MutableProfileData = {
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
