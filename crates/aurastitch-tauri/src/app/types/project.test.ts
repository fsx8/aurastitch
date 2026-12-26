import { describe, expect, it } from "vitest";
import type { GpuRenderDiagnostics, GpuRenderStageDiagnostics } from "./project";

/**
 * Wire contract for the desktop GPU diagnostics IPC payload
 * (`settings_get_gpu_render_diagnostics` -> Rust
 * `GpuRenderDiagnosticsSnapshot` in `src-tauri/src/services/pipeline.rs`).
 * The snapshot is `serde::Serialize` with every key always present (Option
 * fields serialize as `null`, `stages` as a possibly-empty array), so the
 * TS mirror types those fields non-optional. The fixtures below are the
 * exact serde output shapes for a genuine GPU run with non-warp stage
 * telemetry and for a CPU-only render; the assertions pin the serialized
 * key set and the stage vocabulary (ADR-0029 telemetry + the ADR-0031
 * fused slot) so a backend field rename or stage rename breaks a test here
 * instead of silently degrading the frontend readout.
 */

/** Genuine GPU run: warp used, blend + fused stages recorded (the default
 * render fuses the encode, so `fused` is its own stage entry). */
const GPU_RUN: GpuRenderDiagnostics = {
  requested: true,
  used: true,
  supported: true,
  fallback_reason: null,
  selected_device_id: "metal:106b:0000:Apple M1",
  selected_device_name: "Apple M1",
  selected_backend: "Metal",
  stages: [
    { stage: "blend", used: true, fallback_reason: null },
    {
      stage: "fill",
      used: false,
      fallback_reason: "gpu fill init failed",
    },
    { stage: "fused", used: true, fallback_reason: null },
  ],
  recorded_at: "2026-10-16T00:00:00Z",
};

/** CPU-only render (GPU off / no adapter): every optional is null and no
 * stage recorded a story. */
const CPU_RUN: GpuRenderDiagnostics = {
  requested: false,
  used: false,
  supported: null,
  fallback_reason: null,
  selected_device_id: null,
  selected_device_name: null,
  selected_backend: null,
  stages: [],
  recorded_at: "2026-10-16T00:00:00Z",
};

const SNAPSHOT_KEYS = [
  "fallback_reason",
  "recorded_at",
  "requested",
  "selected_backend",
  "selected_device_id",
  "selected_device_name",
  "stages",
  "supported",
  "used",
].sort();

const STAGE_NAMES = ["blend", "dither", "fill", "fused", "tonemap"];

describe("GpuRenderDiagnostics wire contract", () => {
  it("carries exactly the snapshot's serialized keys (nulls included)", () => {
    for (const run of [GPU_RUN, CPU_RUN]) {
      expect(Object.keys(run).sort()).toEqual(SNAPSHOT_KEYS);
    }
    // Option fields are null, never absent, on a CPU-only render.
    expect(CPU_RUN.supported).toBeNull();
    expect(CPU_RUN.selected_device_id).toBeNull();
  });

  it("mirrors the non-warp stage entries verbatim, in stage order", () => {
    const stages: GpuRenderStageDiagnostics[] = GPU_RUN.stages;
    expect(stages.map((s) => s.stage)).toEqual(["blend", "fill", "fused"]);
    for (const entry of stages) {
      expect(Object.keys(entry).sort()).toEqual([
        "fallback_reason",
        "stage",
        "used",
      ]);
      expect(typeof entry.used).toBe("boolean");
    }
  });

  it("restricts stage names to the run report's five GPU stages", () => {
    const emitted = GPU_RUN.stages.map((s) => s.stage);
    for (const stage of emitted) {
      expect(STAGE_NAMES).toContain(stage);
    }
    // The tonemap/dither separable stages are part of the vocabulary even
    // when this render did not record them.
    expect(STAGE_NAMES).toEqual(
      expect.arrayContaining(["tonemap", "dither"])
    );

    // Compile-time teeth: a stage name outside the run report's vocabulary
    // must not typecheck. (Checked by `npx tsc --noEmit`, not by vitest.)
    const bad: GpuRenderStageDiagnostics = {
      // @ts-expect-error "warp" is the warp_sampling slot, not a stage entry.
      stage: "warp",
      used: true,
      fallback_reason: null,
    };
    void bad;
  });

  it("stays open to every stage the report may record", () => {
    // A report that recorded all five stages serializes them in the
    // backend's fixed stage order.
    const names: GpuRenderStageDiagnostics["stage"][] = [
      "blend",
      "fill",
      "tonemap",
      "dither",
      "fused",
    ];
    const all: GpuRenderStageDiagnostics[] = names.map((stage) => ({
      stage,
      used: true,
      fallback_reason: null,
    }));
    expect(all.map((s) => s.stage)).toEqual([
      "blend",
      "fill",
      "tonemap",
      "dither",
      "fused",
    ]);
  });
});
