/**
 * Interop + weight parity tests: the read mapping
 * (extras.gains / extras.seam → Scene) and the exact `feather_weight` port
 * (warp.rs:836-848) the GLSL blend weight mirrors.
 */

import { describe, expect, it } from "vite-plus/test";
import type { PanobellaProjectV1 } from "../../app/types";
import { identityMatrix, Scene, type SceneImage } from "./core/Scene";
import { applyProjectToScene, type RenderExtras } from "./interop";
import { featherWeight } from "./math/weights";

function projectFixture(): PanobellaProjectV1 {
  return {
    version: 1,
    images: [
      { id: 0, image: { path: "/a.png" }, enabled: true, lens_group_id: null },
      { id: 1, image: { path: "/b.png" }, enabled: true, lens_group_id: null },
      { id: 2, image: { path: "/c.png" }, enabled: false, lens_group_id: null },
    ],
    control_points: null,
    control_point_assistant: null,
    rig: null,
    stereo: null,
    metadata: null,
    metadata_placement: null,
    editor: {
      global_yaw_deg: 5,
      global_pitch_deg: -2,
      global_roll_deg: 0,
      projection: "Rectilinear",
      projection_settings: {},
      crop_rect: { x: 8, y: 4, width: 300, height: 200 },
      output_width: 2048,
      output_height: 1024,
      rectilinear_hfov_deg: 100,
      view_offset_u: 0.25,
      view_offset_v: -0.125,
    },
    editor_ui: {
      overlays: {},
      detail_viewer: { mode: "zoom", zoom: 4, source_image_id: null },
    },
  } as unknown as PanobellaProjectV1;
}

function sceneWith(extras: RenderExtras | null, hidden: Set<number> | null = null): Scene {
  const scene = new Scene();
  applyProjectToScene(scene, projectFixture(), extras, hidden);
  return scene;
}

describe("§5.2 read mapping (extras → Scene)", () => {
  it("solved gains beat project overrides which beat 1", () => {
    const scene = sceneWith({
      gains: { "0": [1.5, 1.4, 1.3] },
      seam: null,
    });
    expect(scene.getImage(0)?.gainRgb).toEqual([1.5, 1.4, 1.3]);
  });

  it("missing solved gains fall back to overrides then 1", () => {
    const project = projectFixture();
    (
      project.images[1] as unknown as { exposure_gain_rgb?: [number, number, number] }
    ).exposure_gain_rgb = [0.9, 0.8, 0.7];
    const scene = new Scene();
    applyProjectToScene(scene, project, null, null);
    expect(scene.getImage(1)?.gainRgb).toEqual([0.9, 0.8, 0.7]);
    expect(scene.getImage(2)?.gainRgb).toEqual([1, 1, 1]);
  });

  it("clipped white follows the brightest gain of the enabled images, at most one", () => {
    const white = (gains: RenderExtras["gains"]) =>
      sceneWith({ gains, seam: null }).getImage(0)?.whiteRgb;
    expect(white({ "0": [0.6, 0.6, 0.6], "1": [1.2, 1, 0.9] })).toEqual([1, 1, 0.9]);
    // One common white balance stays on white.
    expect(white({ "0": [1, 0.93, 0.87], "1": [1, 0.93, 0.87] })).toEqual([1, 0.93, 0.87]);
    // Image 2 is disabled and does not count.
    expect(white({ "0": [0.6, 0.6, 0.6], "1": [0.6, 0.6, 0.6], "2": [1, 1, 1] })).toEqual([
      0.6, 0.6, 0.6,
    ]);
  });

  it("extras.seam (backend RenderExtrasSnapshot.seam) lands on the scene", () => {
    const seam = { width: 4, height: 2, labels: [1, 1, 2, 2, 1, 1, 2, 2] };
    const scene = sceneWith({ gains: null, seam });
    expect(scene.seamLabels).toBe(seam);
    const without = sceneWith({ gains: null, seam: null });
    expect(without.seamLabels).toBeNull();
    expect(sceneWith(null).seamLabels).toBeNull();
  });

  it("layer visibility hides images without touching the project", () => {
    const visible = sceneWith(null, new Set([1]));
    expect(visible.getImage(1)?.visible).toBe(false);
    expect(visible.getImage(0)?.visible).toBe(true);
    // Disabled images never draw regardless of the layer set.
    expect(visible.getImage(2)?.enabled).toBe(false);
    expect(visible.drawable().map((image: SceneImage) => image.id)).toEqual([0]);
  });
});

describe("feather_weight port (warp.rs:836-848)", () => {
  it("matches the engine formula on hand-computed values", () => {
    // 32px soft edge on a 512x256 image: d = min(dx, dy), weight = d/32.
    expect(featherWeight(512, 256, 0, 0)).toBe(0);
    expect(featherWeight(512, 256, 32, 32)).toBeCloseTo(1);
    expect(featherWeight(512, 256, 16, 100)).toBeCloseTo(0.5);
    // Tiny images clamp the edge to ≥1px: interior pixel 1 → weight 1.
    expect(featherWeight(3, 3, 1, 1)).toBe(1);
    expect(featherWeight(2, 2, 0, 0)).toBe(0);
    expect(featherWeight(0, 0, 0, 0)).toBe(0);
    // The GLSL sample pass uses the same distance-to-edge form (u_mode=1);
    // kept in sync by review + the golden frame fixtures.
  });
});

describe("input lens model mapping (ADR-0022, pose.lens → Scene intrinsics)", () => {
  function sceneWithPose(lens: unknown): Scene {
    const project = projectFixture();
    (
      project as unknown as {
        camera_solution: { poses: Record<string, unknown> } | null;
      }
    ).camera_solution = {
      poses: {
        "0": {
          rotation: [
            [1, 0, 0],
            [0, 1, 0],
            [0, 0, 1],
          ],
          focal_length_px: 800,
          lens,
        },
      },
    };
    const scene = new Scene();
    applyProjectToScene(scene, project, null, null);
    return scene;
  }

  it("a fisheye pose carries the model kind + fisheye circle params", () => {
    const scene = sceneWithPose({
      fx: 81.48733086305042,
      fy: 81.48733086305042,
      cx: 255.5,
      cy: 127.5,
      k1: 0,
      k2: 0,
      k3: 0,
      p1: 0,
      p2: 0,
      kind: "FisheyeEquidistant",
      fisheye: { format: "Fullframe", fov_deg: 210 },
    });
    const intr = scene.getImage(0)!.intrinsics;
    expect(intr.kind).toBe("lens");
    expect(intr).toEqual({
      kind: "lens",
      lens: expect.objectContaining({
        kind: "FisheyeEquidistant",
        fisheye: { format: "Fullframe", fov_deg: 210 },
        fx: 81.48733086305042,
      }),
    });
  });

  it("a legacy pose (no kind/fisheye fields) stays pinhole+radtan", () => {
    const scene = sceneWithPose({
      fx: 500,
      fy: 500,
      cx: 255.5,
      cy: 127.5,
      k1: 0.15,
      k2: 0,
      k3: 0,
      p1: 0,
      p2: 0,
    });
    const intr = scene.getImage(0)!.intrinsics;
    expect(intr).toEqual({
      kind: "lens",
      lens: expect.objectContaining({
        kind: "PinholeRadtan",
        fisheye: { format: "Circular", fov_deg: 180 },
        k1: 0.15,
      }),
    });
  });

  it("a fisheye pose with the default circle omitted degrades to circular 180°", () => {
    // The wire omits `fisheye` entirely when it equals the serde default
    // (circular 180°) — exactly the pe_frame_fixtures fisheye cases.
    const scene = sceneWithPose({
      fx: 81.48733086305042,
      fy: 81.48733086305042,
      cx: 255.5,
      cy: 127.5,
      k1: 0,
      k2: 0,
      k3: 0,
      p1: 0,
      p2: 0,
      kind: "FisheyeEquidistant",
    });
    const intr = scene.getImage(0)!.intrinsics;
    expect(intr.kind === "lens" && intr.lens.fisheye).toEqual({
      format: "Circular",
      fov_deg: 180,
    });
  });
});
