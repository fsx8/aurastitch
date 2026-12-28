import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import type { ProjectOptimizeV1 } from "../../app/types/editor";
import { I18nProvider } from "../../i18n";
import { distortionPreset, applyDistortionPreset, OptimizerPanel } from "./OptimizerPanel";

vi.mock("../../runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
    appPreviewImage: vi.fn(async () => ({ url: "data:image/png;base64,AAA" })),
    revokePreviewUrl: vi.fn(),
  };
});

import { appInvoke } from "../../runtime";

const mockedInvoke = vi.mocked(appInvoke);

function baseOptimize(overrides: Partial<ProjectOptimizeV1> = {}): ProjectOptimizeV1 {
  return {
    lens_grouping: "exif",
    focal_bin_mm: 0,
    optimize_poses: true,
    fixed_images: [0],
    optimize_lens: true,
    optimize_distortion: true,
    optimize_principal_point: false,
    optimize_shift: true,
    optimize_viewpoint: false,
    viewpoint_plane_axis: "z",
    robust_loss: "huber",
    self_calib: "off",
    self_calib_iters: 5,
    optimize_rolling_shutter: false,
    vignetting: "off",
    vignetting_terms: 2,
    vignetting_lambda: 0.5,
    ca: "off",
    ca_model: "scale",
    excluded_images: null,
    ...overrides,
  };
}

function makeState(overrides: Partial<ProjectStateResponse["project"]> = {}): ProjectStateResponse {
  const image = (id: number) => ({
    id,
    image: { path: `/profile/images/boat${id + 1}.jpg` },
    enabled: true,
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
    solution_stale: false,
    project: {
      version: 1,
      stitch_mode: "panorama",
      images: [image(0), image(1), image(2)],
      optimize: baseOptimize(),
      camera_solution: {
        version: 1,
        poses: {},
        inputs_hash: "h",
        mean_reprojection_error_px: 0.75,
        solver: "test",
      },
      ...overrides,
    } as ProjectStateResponse["project"],
  } as ProjectStateResponse;
}

function Harness({ state }: { state: ProjectStateResponse }) {
  return (
    <I18nProvider>
      <AppStoreProvider>
        <Panel state={state} />
      </AppStoreProvider>
    </I18nProvider>
  );
}

function Panel({ state }: { state: ProjectStateResponse }) {
  const setProjectState = useAppStore((store) => store.setProjectState);
  React.useEffect(() => setProjectState(state), [setProjectState, state]);
  return <OptimizerPanel />;
}

afterEach(() => {
  mockedInvoke.mockReset();
});

describe("OptimizerPanel", () => {
  it("renders the simple controls and runs the optimizer", async () => {
    mockedInvoke.mockResolvedValue("job-1");
    render(<Harness state={makeState()} />);
    expect(screen.getByText("Anchor image:")).toBeTruthy();
    expect(screen.getByText("Optimize lens focal length:")).toBeTruthy();
    expect(screen.getByText("Minimize lens distortion:")).toBeTruthy();
    expect(screen.getByText("Heavy + lens shift")).toBeTruthy();

    fireEvent.click(screen.getByText(/^Run Optimizer/));
    await waitFor(() => {
      const runCall = mockedInvoke.mock.calls.find(([cmd]) => cmd === "optimizer_run");
      expect(runCall).toBeTruthy();
      expect(runCall![1]).toEqual({ initialize: false });
    });
  });

  it("maps ProjectOptimizeV1 to the distortion preset", () => {
    expect(distortionPreset(baseOptimize({ optimize_distortion: false }))).toBe("none");
    expect(distortionPreset(baseOptimize({ optimize_shift: false }))).toBe("light");
    expect(
      distortionPreset(baseOptimize({ optimize_shift: false, optimize_principal_point: true })),
    ).toBe("heavy");
    expect(distortionPreset(baseOptimize())).toBe("heavy_shift");
    const applied = applyDistortionPreset(
      baseOptimize({ optimize_distortion: false, optimize_shift: false }),
      "light",
    );
    expect(applied.optimize_distortion).toBe(true);
    expect(applied.optimize_principal_point).toBe(false);
    expect(applied.optimize_shift).toBe(false);
  });

  it("advanced mode disables the unbacked entries with tooltips and exposes the matrices", async () => {
    render(<Harness state={makeState()} />);
    fireEvent.click(screen.getByText(/^Advanced/));
    // Unbacked global entries render disabled.
    const fisheye = screen.getByLabelText("Fisheye factor") as HTMLInputElement;
    expect(fisheye.disabled).toBe(true);
    // The tooltip is user-facing now, no plan-speak.
    expect(fisheye.title).toMatch(/stays disabled/);
    expect(fisheye.title).not.toMatch(/plan rule 9/i);
    expect((screen.getByLabelText("Shear (horz)") as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByLabelText("Shear (vert)") as HTMLInputElement).disabled).toBe(true);
    // Bottom line-CP posture (§5.3).
    expect(screen.getByText("Level in second pass")).toBeTruthy();
    expect((screen.getByLabelText("Link roll") as HTMLInputElement).disabled).toBe(true);
    // Per-image matrix: anchor row (image 1 = fixed_images[0]) unchecked+disabled.
    const anchorBox = screen.getByLabelText("Optimize yaw of image 1") as HTMLInputElement;
    expect(anchorBox.disabled).toBe(true);
    const otherBox = screen.getByLabelText("Optimize yaw of image 2") as HTMLInputElement;
    expect(otherBox.disabled).toBe(false);
    // "Use control points of" checklist backed by excluded_images.
    expect(screen.getByTestId("opt-use-cp-1")).toBeTruthy();
  });

  it("toggling a per-image row persists excluded_images via project_set_optimize", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "project_set_optimize") {
        return makeState({
          optimize: baseOptimize({ excluded_images: [1] }),
        });
      }
      return null;
    });
    render(<Harness state={makeState()} />);
    fireEvent.click(screen.getByText(/^Advanced/));
    fireEvent.click(screen.getByLabelText("Optimize yaw of image 2"));
    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "project_set_optimize");
      expect(call).toBeTruthy();
      const settings = (call![1] as { settings: ProjectOptimizeV1 }).settings;
      expect(settings.excluded_images).toEqual([1]);
    });
  });

  it("per-image Viewpoint dropdown defaults to Optimize and persists viewpoint_modes", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "project_set_optimize") {
        return makeState({
          optimize: baseOptimize({ viewpoint_modes: { "1": "reset" } }),
        });
      }
      return null;
    });
    render(<Harness state={makeState()} />);
    fireEvent.click(screen.getByText(/^Advanced/));

    // Every image starts at Optimize (the historical global behavior).
    const first = screen.getByLabelText("Viewpoint of image 1") as HTMLSelectElement;
    expect(first.value).toBe("optimize");

    // Switching image 2 to Reset persists only the non-default entry, keyed
    // by image id.
    const second = screen.getByLabelText("Viewpoint of image 2") as HTMLSelectElement;
    fireEvent.change(second, { target: { value: "reset" } });
    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "project_set_optimize");
      expect(call).toBeTruthy();
      const settings = (call![1] as { settings: ProjectOptimizeV1 }).settings;
      expect(settings.viewpoint_modes).toEqual({ "1": "reset" });
    });
  });

  it("returning a per-image Viewpoint to Optimize drops the entry", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "project_set_optimize") {
        return makeState({ optimize: baseOptimize() });
      }
      return null;
    });
    render(
      <Harness
        state={makeState({ optimize: baseOptimize({ viewpoint_modes: { "2": "keep" } }) })}
      />,
    );
    fireEvent.click(screen.getByText(/^Advanced/));
    const third = screen.getByLabelText("Viewpoint of image 3") as HTMLSelectElement;
    expect(third.value).toBe("keep");
    fireEvent.change(third, { target: { value: "optimize" } });
    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "project_set_optimize");
      expect(call).toBeTruthy();
      const settings = (call![1] as { settings: ProjectOptimizeV1 }).settings;
      expect(settings.viewpoint_modes).toBeNull();
    });
  });

  it("the Hor/vert control points dropdown persists level_second_pass", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "project_set_optimize") {
        return makeState({ optimize: baseOptimize({ level_second_pass: true }) });
      }
      return null;
    });
    render(<Harness state={makeState()} />);
    fireEvent.click(screen.getByText(/^Advanced/));

    const dropdown = screen.getByLabelText("Hor / vert control points:") as HTMLSelectElement;
    expect(dropdown.value).toBe("none");
    fireEvent.change(dropdown, { target: { value: "level_second" } });
    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "project_set_optimize");
      expect(call).toBeTruthy();
      const settings = (call![1] as { settings: ProjectOptimizeV1 }).settings;
      expect(settings.level_second_pass).toBe(true);
    });
  });
});
