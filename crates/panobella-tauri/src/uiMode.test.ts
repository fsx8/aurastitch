import { describe, expect, it } from "vite-plus/test";
import { collectHiddenAdvancedIndicators, normalizeUiMode, normalizeUiTabId } from "./uiMode";

function makeProject(overrides: any = {}) {
  return {
    stitch_mode: "panorama",
    images: [
      {
        id: 0,
        image: { path: "/abs/a.png" },
        enabled: true,
        viewpoint_correction: false,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0,
        camera_metadata_override: null,
        exposure_group_id: null,
        wb_group_id: null,
      },
      {
        id: 1,
        image: { path: "/abs/b.png" },
        enabled: true,
        viewpoint_correction: false,
        wb_kelvin_offset: 0,
        wb_tint_offset: 0,
        camera_metadata_override: null,
        exposure_group_id: null,
        wb_group_id: null,
      },
    ],
    metadata_placement: {
      enabled: true,
      already_positioned_mode: "auto",
      images: {},
    },
    control_point_assistant: {
      exclude_from_mask_red: false,
      mask_red_threshold: 128,
      sensitivity_preset: "default",
      exclusion_rects: {},
    },
    patches: [],
    photometric: {
      exposure_comp: "on",
      exposure_mode: "scalar",
      // Real Rust defaults (project photometric.rs): wb_kelvin 5500, smoothness 0.1.
      wb_kelvin: 5500,
      wb_tint: 0,
      hdr_workflow: "none",
      seam_mode: "simple",
      seam_priority_weight: 1,
      seam_smoothness_weight: 0.1,
      mask_behavior: "transparent",
      vignetting_strength: 1,
      tonemap: { exposure: 0, contrast: 1, saturation: 1, gamma: 2.2 },
      raw_preprocess: { noise_reduction: false, ca_removal: false },
    },
    optimize: {
      vignetting: "off",
      ca: "off",
      optimize_viewpoint: false,
      optimize_rolling_shutter: false,
      rolling_shutter_default: null,
    },
    lens_profiles: [],
    lens_profile_bindings: {},
    lens_group_camera_overrides: {},
    lens_db_decisions: {},
    editor: {
      projection: "spherical",
      view_offset_u: 0,
      view_offset_v: 0,
    },
    color_management: {
      enabled: false,
      ocio_config: null,
      view: "Unmanaged",
    },
    output: {
      ldr_profile: "auto",
      hdr_profile: "auto",
    },
    parallax: {
      mode: "off",
      planes: [],
      depth_hints: { enabled: false },
    },
    straighten_constraints: [],
    response_curves: [],
    image_response_curves: {},
    lens_group_response_curves: {},
    editor_ui: { annotations: { layers: [] } },
    rig: null,
    stereo: null,
    ...overrides,
  };
}

describe("uiMode helpers", () => {
  it("normalizes invalid values to simple", () => {
    expect(normalizeUiMode(undefined)).toBe("simple");
    expect(normalizeUiMode(null)).toBe("simple");
    expect(normalizeUiMode("unexpected")).toBe("simple");
    expect(normalizeUiMode("advanced")).toBe("advanced");
  });

  it("maps older tab ids onto the panels via the shim", () => {
    expect(normalizeUiTabId("assistant")).toBe("project_assistant");
    expect(normalizeUiTabId("source_images")).toBe("source_images");
    expect(normalizeUiTabId("lens_profiles")).toBe("lens_settings");
    // The editor canvas interim host moved to the Exposure surface.
    expect(normalizeUiTabId("editor")).toBe("exposure");
    // the Mask panel exists — the older masking id lands there.
    expect(normalizeUiTabId("masking")).toBe("mask");
    expect(normalizeUiTabId("retouch")).toBe("image_parameters");
    expect(normalizeUiTabId("photometric")).toBe("exposure");
    expect(normalizeUiTabId("export")).toBe("create_panorama");
    expect(normalizeUiTabId("create")).toBe("create_panorama");
    // Diagnostics (dialog) and Batch Center (Batch Stitcher surface)
    // lost their top-level workspaces.
    expect(normalizeUiTabId("batch_center")).toBe("batch_stitcher");
    expect(normalizeUiTabId("batch_builder")).toBe("batch_builder");
    expect(normalizeUiTabId("diagnostics")).toBe("project_assistant");
  });

  it("accepts the panel and utility ids and defaults unknowns", () => {
    for (const id of [
      "project_assistant",
      "source_images",
      "lens_settings",
      "crop",
      "mask",
      "image_parameters",
      "control_points",
      "optimizer",
      "exposure",
      "project_settings",
      "preview",
      "metadata",
      "create_panorama",
      "batch_stitcher",
    ] as const) {
      expect(normalizeUiTabId(id)).toBe(id);
    }
    expect(normalizeUiTabId("cp_table")).toBe("control_points");
    expect(normalizeUiTabId("panorama_editor")).toBe("preview");
    expect(normalizeUiTabId("detail_viewer")).toBe("preview");
    expect(normalizeUiTabId("nonsense")).toBe("project_assistant");
    expect(normalizeUiTabId(null)).toBe("project_assistant");
    expect(normalizeUiTabId(undefined)).toBe("project_assistant");
  });

  it("returns no hidden-state indicators for safe defaults", () => {
    expect(collectHiddenAdvancedIndicators(makeProject())).toEqual([]);
  });

  it("detects hidden advanced state across multiple areas", () => {
    const indicators = collectHiddenAdvancedIndicators(
      makeProject({
        rig: { version: 1, slots: [], instances: [] },
        stereo: { enabled: true },
        control_point_assistant: {
          exclude_from_mask_red: true,
          mask_red_threshold: 150,
          sensitivity_preset: "default",
          exclusion_rects: {},
        },
        patches: [{ id: "patch-1" }],
        photometric: {
          exposure_comp: "strong",
          exposure_mode: "rgb",
          wb_kelvin: 7200,
          wb_tint: 0.2,
          hdr_workflow: "merge_to_hdr",
          seam_mode: "graphcut",
          seam_priority_weight: 2,
          seam_smoothness_weight: 0.25,
          mask_behavior: "seam_only",
          vignetting_strength: 1.4,
          tonemap: { exposure: 1, contrast: 1.5, saturation: 0.8, gamma: 2.4 },
          raw_preprocess: { noise_reduction: true, ca_removal: false },
        },
        lens_profile_bindings: { lg0: { profile_id: "profile-1" } },
        color_management: { enabled: true, ocio_config: "/cfg.ocio", view: "ACES 1.0 SDR-video" },
        output: { ldr_profile: "display_p3", hdr_profile: "linear_rec2020" },
        parallax: { mode: "planes", planes: [{ axis: "z" }], depth_hints: { enabled: true } },
      }),
    );

    expect(indicators.map((indicator) => indicator.id)).toEqual([
      "alignment",
      "masking",
      "retouch",
      "photometric",
      "lens",
      "editor",
    ]);
  });

  it("treats per-image overrides and response curves as advanced state", () => {
    const indicators = collectHiddenAdvancedIndicators(
      makeProject({
        images: [
          {
            id: 0,
            image: { path: "/abs/a.png" },
            enabled: true,
            viewpoint_correction: true,
            wb_kelvin_offset: 250,
            wb_tint_offset: 0.15,
            camera_metadata_override: { camera_make: "Panobella" },
            exposure_group_id: "exp-1",
            wb_group_id: "wb-1",
          },
        ],
        metadata_placement: {
          enabled: false,
          already_positioned_mode: "off",
          images: { "0": { enabled: false } },
        },
        response_curves: [{ id: "curve-1" }],
        image_response_curves: { "0": { explicit: { asset_id: "curve-1" } } },
      }),
    );

    expect(indicators.find((indicator) => indicator.id === "alignment")).toBeTruthy();
    expect(indicators.find((indicator) => indicator.id === "editor")).toBeTruthy();
  });

  it("detects advanced photometric state that was previously hidden from simple mode warnings", () => {
    const indicators = collectHiddenAdvancedIndicators(
      makeProject({
        photometric: {
          exposure_comp: "on",
          exposure_mode: "scalar",
          exposure_reference_id: 1,
          wb_kelvin: 6500,
          wb_tint: 0,
          hdr_workflow: "none",
          seam_mode: "simple",
          seam_priority_weight: 1,
          seam_smoothness_weight: 1,
          mask_behavior: "transparent",
          vignetting_strength: 1,
          tonemap: { exposure: 0, contrast: 1, saturation: 1, gamma: 2.2 },
          raw_preprocess: { noise_reduction: false, ca_removal: false },
        },
        optimize: {
          vignetting: "estimate",
          vignetting_terms: 2,
          vignetting_lambda: 0.2,
          ca: "off",
          optimize_poses: false,
          optimize_viewpoint: true,
          viewpoint_plane_axis: "x",
          optimize_rolling_shutter: true,
          rolling_shutter_default: {
            enabled: true,
            scan_direction: "top_to_bottom",
            yaw_rad: 0.01,
            pitch_rad: 0,
            roll_rad: 0,
          },
        },
      }),
    );

    expect(indicators.find((indicator) => indicator.id === "photometric")).toBeTruthy();
  });
});
