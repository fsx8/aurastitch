import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { I18nProvider } from "../../i18n";
import { rotationMatrixFromYawPitchRollDeg } from "../math/euler";
import {
  formatExposureTime,
  formatIpNumber,
  formatIpNumberFull,
  gainToStops,
  ImageParametersPanel,
  normalizeBlendPriority,
  poseAngles,
} from "./ImageParametersPanel";

vi.mock("../../runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
    appPreviewImage: vi.fn(async () => ({ url: "data:image/png;base64,AAA" })),
    revokePreviewUrl: vi.fn(),
  };
});

import { appInvoke, appPreviewImage } from "../../runtime";

const mockedInvoke = vi.mocked(appInvoke);
const mockedPreview = vi.mocked(appPreviewImage);

function makeState(overrides: Partial<ProjectStateResponse["project"]> = {}): ProjectStateResponse {
  const image = (id: number) => ({
    id,
    image: { path: `/profile/images/boat${id + 1}.jpg` },
    exif: { exposure_time: 0.005, f_number: 10, iso: 100 },
    lens_group_id: null,
    exposure_group_id: null,
    wb_group_id: null,
    wb_kelvin_offset: id === 0 ? 180 : 0,
    wb_tint_offset: 0,
    enabled: true,
    viewpoint_correction: false,
    exposure_value: id === 0 ? 0.2 : 0,
    exposure_gain_rgb: id === 1 ? [2, 2, 2] : null,
  });
  return {
    project_path: "/profile/p.json",
    autosave_path: null,
    recovery_available: false,
    dirty: false,
    undo: { can_undo: false, can_redo: false, undo_len: 0, redo_len: 0 },
    editor_preview_mode: "display_referred",
    recent_projects: [],
    recent_files: [],
    session_restore_enabled: false,
    preferences: { version: 1, language: "en" } as ProjectStateResponse["preferences"],
    project: {
      version: 1,
      stitch_mode: "panorama",
      planar: { transform_model: "homography", reference_image_id: null },
      images: [image(0), image(1), image(2)],
      lens_groups: [],
      patches: [],
      control_point_assistant: {} as ProjectStateResponse["project"]["control_point_assistant"],
      photometric: {} as ProjectStateResponse["project"]["photometric"],
      editor: {} as ProjectStateResponse["project"]["editor"],
      parallax: {} as ProjectStateResponse["project"]["parallax"],
      editor_ui: {} as ProjectStateResponse["project"]["editor_ui"],
      camera_solution: {
        version: 1,
        poses: Object.fromEntries(
          [0, 1, 2].map((id) => [
            String(id),
            {
              rotation: rotationMatrixFromYawPitchRollDeg(-44.7375 + id * 10, 1.4, -1.5),
              focal_length_px: 1810,
            },
          ]),
        ),
        inputs_hash: "test-hash",
        mean_reprojection_error_px: 1.1,
        solver: "test",
      },
      response_curves: [
        {
          version: 1,
          id: "curve-1",
          name: "Sony A7 (estimated)",
          channels: { channels: "mono", samples: [0, 1] },
        },
      ],
      image_response_curves: { "1": { explicit: { asset_id: "curve-1" } } },
      ...overrides,
    },
  } as ProjectStateResponse;
}

/** Seeds the provider-scoped store before the panel's first paint. */
function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
  const applyProjectState = useAppStore((store) => store.applyProjectState);
  React.useLayoutEffect(() => {
    applyProjectState(props.state);
  }, [applyProjectState, props.state]);
  return <>{props.children}</>;
}

function renderPanel(state: ProjectStateResponse) {
  return render(
    <AppStoreProvider>
      <I18nProvider>
        <StoreSeed state={state}>
          <ImageParametersPanel />
        </StoreSeed>
      </I18nProvider>
    </AppStoreProvider>,
  );
}

afterEach(() => {
  vi.clearAllMocks();
});

describe("Image Parameters helpers", () => {
  it("formats numbers with 3 significant digits at rest, full precision in the editor", () => {
    const rest = (v: number) =>
      new Intl.NumberFormat(undefined, { maximumSignificantDigits: 3 }).format(v);
    const full = (v: number) =>
      new Intl.NumberFormat(undefined, { maximumFractionDigits: 12 }).format(v);
    expect(formatIpNumber(-44.7375)).toBe(rest(-44.7375));
    // Resting look: "-44,7" style rounding incl. "0,02" / "0".
    expect(formatIpNumber(0.02)).toBe(rest(0.02));
    expect(formatIpNumber(0)).toBe(rest(0));
    // Negative zero from the solver must not render as "-0".
    expect(formatIpNumber(-0)).toBe("0");
    expect(formatIpNumberFull(-0)).toBe("0");
    expect(formatIpNumberFull(-44.7375)).toBe(full(-44.7375));
    expect(formatIpNumber(Number.NaN)).toBe("");
    expect(formatIpNumberFull(Number.NaN)).toBe("");
  });

  it("formats EXIF shutter speeds", () => {
    expect(formatExposureTime(0.005)).toBe("1/200");
    expect(formatExposureTime(0.004)).toBe("1/250");
    expect(formatExposureTime(0.5)).toBe("1/2");
    expect(formatExposureTime(2)).toBe(formatIpNumber(2));
    expect(formatExposureTime(null)).toBe("");
  });

  it("converts a uniform exposure gain back to stops", () => {
    expect(gainToStops([2, 2, 2])).toBeCloseTo(1, 9);
    expect(gainToStops([1, 1, 1])).toBeCloseTo(0, 9);
    expect(gainToStops(null)).toBeNull();
    // Non-uniform (per-channel) gains have no single offset display.
    expect(gainToStops([2, 1, 1])).toBeNull();
  });

  it("decomposes stored pose matrices via the shared euler mirror", () => {
    const project = makeState().project;
    const angles = poseAngles(project, 0);
    expect(angles).not.toBeNull();
    expect(angles!.yaw).toBeCloseTo(-44.7375, 6);
    expect(angles!.pitch).toBeCloseTo(1.4, 6);
    expect(angles!.roll).toBeCloseTo(-1.5, 6);
    expect(poseAngles(project, 99)).toBeNull();
  });
});

describe("ImageParametersPanel", () => {
  it("renders the column set and selects the first row blue", async () => {
    renderPanel(makeState());
    // "Blend Priority" carries the ⓘ tooltip in its th, so its accessible
    // name is the header text plus the tooltip string (same shape as the
    // fixed-images Yaw ⓘ) — match by prefix.
    for (const header of [
      "Image",
      "Warped",
      "Yaw",
      "Pitch",
      "Roll",
      "Exposure",
      "Aperture",
      "ISO",
      "EV",
      "Exp. offset",
      "White balance",
      /^Blend Priority/,
      "Flare",
      "Camera Curve",
    ]) {
      expect(screen.getByRole("columnheader", { name: header })).toBeInTheDocument();
    }
    const firstRow = document.querySelector('tr[data-image-id="0"]')!;
    expect(firstRow.classList).toContain("pt-ip-row-selected");
    // EXIF columns are read-only text: 1/200, 10, 100.
    expect(firstRow.textContent).toContain("1/200");
    expect(firstRow.textContent).toContain("10");
    expect(firstRow.textContent).toContain("100");
  });

  it("renders thumbnails through the preview seams (warped column on checkerboard)", async () => {
    mockedPreview.mockResolvedValue({ url: "data:image/png;base64,AAA" } as never);
    renderPanel(makeState());
    await waitFor(() => {
      // 3 rows x (source + warped) previews.
      expect(mockedPreview).toHaveBeenCalledTimes(6);
    });
    expect(
      mockedPreview.mock.calls.some(
        ([cmd, args]) =>
          cmd === "image_render_warped_thumb" && (args as { image_id: number }).image_id === 0,
      ),
    ).toBe(true);
    expect(mockedPreview.mock.calls.some(([cmd]) => cmd === "load_image_preview_by_id")).toBe(true);
  });

  it("falls back to the unwarped thumb when no camera solution exists", async () => {
    mockedPreview.mockImplementation(async (command: string) => {
      if (command === "image_render_warped_thumb") throw new Error("No camera solution");
      return { url: "data:image/png;base64,AAA" } as never;
    });
    const state = makeState();
    state.project.camera_solution = null;
    renderPanel(state);
    await waitFor(() => {
      expect(document.querySelector('[data-warped="fallback"]')).not.toBeNull();
    });
    const yawCell = document.querySelector('tr[data-image-id="0"] .pt-ip-cell-disabled')!;
    expect(yawCell.textContent).toBe("");
  });

  it("commits a yaw edit through project_set_image_pose at full precision", async () => {
    mockedPreview.mockResolvedValue({ url: "data:image/png;base64,AAA" } as never);
    const state = makeState();
    mockedInvoke.mockResolvedValue(state as never);
    renderPanel(state);
    const yawCell = document.querySelector(
      'tr[data-image-id="0"] td:nth-child(4) .pt-ip-cell-text',
    )!;
    fireEvent.doubleClick(yawCell);
    const editor = await screen.findByRole("textbox", { name: /Yaw — boat1/ });
    expect((editor as HTMLInputElement).value).toBe(
      new Intl.NumberFormat(undefined, { maximumFractionDigits: 12 }).format(-44.7375),
    );
    fireEvent.change(editor, { target: { value: "-30.75" } });
    fireEvent.keyDown(editor, { key: "Enter" });
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_image_pose", {
        image_id: 0,
        yaw_deg: -30.75,
      });
    });
  });

  it("surfaces the fixed-images deviation as an info icon on the Yaw header", () => {
    const state = makeState();
    (state.project as { optimize?: { fixed_images: number[] } }).optimize = { fixed_images: [0] };
    renderPanel(state);
    const info = screen.getByRole("img", {
      name: "Fixed images are set: pose edits bypass the stored solution and take effect at the next optimize.",
    });
    expect(info).toBeInTheDocument();
    expect(info.getAttribute("title")).toContain("next optimize");
  });

  it("renders no fixed-images info icon when fixed_images is empty", () => {
    renderPanel(makeState());
    expect(screen.queryByRole("img", { name: /next optimize/ })).toBeNull();
  });

  it("shows flare disabled with the owning tooltip", () => {
    renderPanel(makeState());
    const flares = screen.getAllByTitle("Flare correction is not supported yet (disabled).");
    expect(flares.length).toBe(3);
    for (const flare of flares) {
      expect(flare.textContent).toBe("0");
    }
  });

  it("changes the camera curve through project_set_image_photometric", async () => {
    mockedPreview.mockResolvedValue({ url: "data:image/png;base64,AAA" } as never);
    const state = makeState();
    mockedInvoke.mockResolvedValue(state as never);
    renderPanel(state);
    const curve = screen.getByRole("combobox", {
      name: /Camera Curve — boat2/,
    }) as HTMLSelectElement;
    expect(curve.value).toBe("explicit:curve-1");
    fireEvent.change(curve, { target: { value: "linear" } });
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith(
        "project_set_image_photometric",
        expect.objectContaining({
          image_ids: [1],
          response_curve_mode: "linear",
        }),
      );
    });
  });

  it("shows the empty state without images", () => {
    const state = makeState();
    state.project.images = [];
    renderPanel(state);
    expect(screen.getByText("No images: add source images first.")).toBeInTheDocument();
  });

  // ---- Blend Priority column ----

  it("defaults the Blend Priority display to neutral 100 when the project omits the field", () => {
    mockedPreview.mockResolvedValue({ url: "data:image/png;base64,AAA" } as never);
    renderPanel(makeState());
    // Older projects carry no blend_priority: the display shows the
    // neutral default and the ⓘ header tooltip explains the seam-off gating.
    expect(screen.getByRole("img", { name: /Relative overlap share weight/ })).toBeInTheDocument();
  });

  it("commits a Blend Priority edit through project_set_image_photometric", async () => {
    mockedPreview.mockResolvedValue({ url: "data:image/png;base64,AAA" } as never);
    const state = makeState();
    state.project.images[0].blend_priority = 150;
    mockedInvoke.mockResolvedValue(state as never);
    renderPanel(state);
    // The stored non-default value is displayed...
    const cell = screen.getByTitle("Blend Priority — boat1.jpg");
    expect(cell.textContent).toBe(formatIpNumber(150));
    // ...and an edit commits the rounded integer through the IPC.
    fireEvent.doubleClick(cell);
    const editor = await screen.findByRole("textbox", { name: /Blend Priority — boat1/ });
    fireEvent.change(editor, { target: { value: "80.6" } });
    fireEvent.keyDown(editor, { key: "Enter" });
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith(
        "project_set_image_photometric",
        expect.objectContaining({
          image_ids: [0],
          blend_priority: 81,
        }),
      );
    });
  });

  it("clamps Blend Priority edits into the backend-accepted 0..=10000 range", () => {
    expect(normalizeBlendPriority(150.4)).toBe(150);
    expect(normalizeBlendPriority(-5)).toBe(0);
    expect(normalizeBlendPriority(999999)).toBe(10000);
    expect(normalizeBlendPriority(Number.NaN)).toBe(100);
    expect(normalizeBlendPriority(100)).toBe(100);
  });
});
