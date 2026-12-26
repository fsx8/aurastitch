/**
 * Seam-tool integration (seam-editing E2/E3):
 * - the engine's seam gesture batches a drag into ONE onSeamStrokeCommit
 *   callback carrying base-canvas dabs (stroke-level coalescing);
 * - the guard blocks the gesture when seam finding is off;
 * - the window wires a committed stroke to `seam_constraint_apply_stroke`
 *   and requests a settle frame (the E3 re-solve visibility);
 * - the seam-off guard hint renders with its Enable action.
 */

// The harness owns the @tauri-apps mocks — import it FIRST so the mocked
// @tauri-apps/api modules enter the registry before any app module evaluates
// them (a split-brain mock otherwise makes getCurrentWindow hit the real
// Tauri internals, which jsdom does not fake).
// The blank line below keeps the import sorter from moving it.
import { makeState, invokeMock, renderApp } from "../../test/appTestHarness";

import { fireEvent, render, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi, beforeEach } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { I18nProvider } from "../../i18n";
import { resetRendererCapabilityCache } from "../renderer/capability";
import type { PeEngine } from "../renderer/PeEngine";
import { PanoramaEditorWindow } from "./PanoramaEditorWindow";
import { PeCanvas } from "./PeCanvas";
import type { SeamStroke } from "./seam/seamTool";

const ONE_BY_ONE_PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function peState(overrides: Partial<ProjectStateResponse["project"]> = {}): ProjectStateResponse {
  const state = makeState([
    { path: "/abs/a.png", enabled: true },
    { path: "/abs/b.png", enabled: true },
  ]);
  state.project = { ...state.project, ...overrides };
  return state;
}

function primeInvoke(overrides: Array<[string, unknown]> = []) {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
    if (cmd === "editor_render_preview") {
      return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
    }
    if (cmd === "cp_list") return Promise.resolve({ points: [], solution_available: false });
    if (cmd === "grid_inspect") return Promise.resolve({ has_solution: false, rows: [] });
    if (cmd === "seam_constraint_get_overlay") {
      return Promise.resolve({
        png_base64: ONE_BY_ONE_PNG,
        width: 2048,
        height: 1024,
        constraints_present: false,
      });
    }
    for (const [candidate, value] of overrides) {
      if (candidate === cmd) return value;
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

function renderWindow(state: ProjectStateResponse, props: Record<string, unknown> = {}) {
  function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
    const applyProjectState = useAppStore((store) => store.applyProjectState);
    React.useLayoutEffect(() => {
      applyProjectState(props.state);
    }, [applyProjectState, props.state]);
    return <>{props.children}</>;
  }
  return render(
    <I18nProvider>
      <AppStoreProvider>
        <StoreSeed state={state}>
          <PanoramaEditorWindow {...props} />
        </StoreSeed>
      </AppStoreProvider>
    </I18nProvider>,
  );
}

beforeEach(() => {
  resetRendererCapabilityCache();
  invokeMock.mockReset();
});

describe("PeCanvas seam gesture (E2)", () => {
  it("commits ONE stroke per drag with base-canvas dabs", async () => {
    primeInvoke();
    const commits: SeamStroke[] = [];
    let engineRef: PeEngine | null = null;
    const view = renderPeCanvas({
      tool: "seam",
      seamTool: { imageId: 1, erase: false, radius: 24 },
      onSeamStrokeCommit: (stroke: SeamStroke) => commits.push(stroke),
      engineRef: (engine: PeEngine | null) => {
        engineRef = engine;
      },
    });
    const host = await waitFor(() => view.getByTestId("pe-canvas"));
    const canvas = host.querySelector("canvas");
    Object.defineProperty(canvas, "clientWidth", { value: 1024, configurable: true });
    Object.defineProperty(canvas, "clientHeight", { value: 512, configurable: true });

    // A drag: down, several moves, up → exactly one commit.
    engineRef!.onPointerDown({
      button: 0,
      x: 100,
      y: 100,
      shift: false,
      tool: "seam",
      // PeCanvas forwards the guard-approved paint state per event.
      seam: { imageId: 1, erase: false, radius: 24 },
    });
    for (let i = 1; i <= 5; i++) {
      engineRef!.onPointerMove(100 + i * 8, 100 + i * 4);
    }
    expect(engineRef!.activeSeamStroke).not.toBeNull();
    engineRef!.onPointerUp();

    expect(commits).toHaveLength(1);
    const stroke = commits[0];
    expect(stroke.imageId).toBe(1);
    expect(stroke.erase).toBe(false);
    expect(stroke.radius).toBe(24);
    // Dabs land in base-canvas pixels through the engine's texel-center
    // grid: basePx = (px + 0.5)/clientSize * baseSize - 0.5 (identity view,
    // synthetic 1024x512 canvas over the 2048x1024 base).
    expect(stroke.dabs.length).toBeGreaterThanOrEqual(2);
    expect(stroke.dabs[0].x).toBeCloseTo(((100 + 0.5) / 1024) * 2048 - 0.5, 5);
    expect(stroke.dabs[0].y).toBeCloseTo(((100 + 0.5) / 512) * 1024 - 0.5, 5);
    // The in-flight stroke clears after the commit.
    expect(engineRef!.activeSeamStroke).toBeNull();
  });

  it("does not start the gesture when the guard blocks (no seamTool state)", async () => {
    primeInvoke();
    const commits: SeamStroke[] = [];
    let engineRef: PeEngine | null = null;
    const view = renderPeCanvas({
      tool: "seam",
      // The window omits seamTool entirely while the guard blocks.
      onSeamStrokeCommit: (stroke: SeamStroke) => commits.push(stroke),
      engineRef: (engine: PeEngine | null) => {
        engineRef = engine;
      },
    });
    const host = await waitFor(() => view.getByTestId("pe-canvas"));
    const canvas = host.querySelector("canvas");
    Object.defineProperty(canvas, "clientWidth", { value: 1024, configurable: true });
    Object.defineProperty(canvas, "clientHeight", { value: 512, configurable: true });

    engineRef!.onPointerDown({ button: 0, x: 100, y: 100, shift: false, tool: "seam" });
    engineRef!.onPointerMove(140, 120);
    engineRef!.onPointerUp();
    expect(commits).toHaveLength(0);
    // The gesture fell through to the default view-local pan (never paint).
    expect(engineRef!.activeSeamStroke).toBeNull();
  });

  function renderPeCanvas(propsOverride: Record<string, unknown> = {}) {
    const state = peState();
    function Host() {
      const projectState = useAppStore((store) => store.projectState);
      return (
        <PeCanvas
          projectState={projectState}
          extras={null}
          displayMode="warped"
          exposureScale={1}
          hiddenImageIds={null}
          tool="pan"
          cropEditable={false}
          overlay={{
            showGrid: false,
            gridDensity: 3,
            showHorizon: false,
            showMarkers: false,
            showOutlines: false,
            showCropRect: false,
            lineMode: "none",
            showControlPoints: false,
          }}
          onPoseCommit={() => {}}
          onGlobalRotationCommit={() => {}}
          onCropCommit={() => {}}
          onRectHfovCommit={() => {}}
          {...propsOverride}
        />
      );
    }
    function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
      const applyProjectState = useAppStore((store) => store.applyProjectState);
      React.useLayoutEffect(() => {
        applyProjectState(props.state);
      }, [applyProjectState, props.state]);
      return <>{props.children}</>;
    }
    return render(
      <I18nProvider>
        <AppStoreProvider>
          <StoreSeed state={state}>
            <Host />
          </StoreSeed>
        </AppStoreProvider>
      </I18nProvider>,
    );
  }
});

/**
 * Window-level seam-tool coverage runs through the REAL app shell
 * (renderApp): the minimal store-seeded harness does not flush the window's
 * mount effects, and the app-shell path is the one every other PE window
 * test uses (App.editor.test.tsx).
 */

import { screen, within } from "@testing-library/react";
import { PeOverlayRenderer } from "../renderer/PeOverlays";

describe("PE window seam tool (E2/E3, app shell)", () => {
  function mockApp(
    state: ProjectStateResponse,
    extra: Record<string, (args: Record<string, unknown>) => unknown> = {},
  ) {
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "app_register_session_target" || cmd === "app_unregister_session_target")
        return Promise.resolve(null);
      if (cmd === "app_open_path_in_new_window") return Promise.resolve(null);
      if (cmd === "settings_list_gpu_devices") return Promise.resolve([]);
      if (cmd === "settings_set_restore_last_session") return Promise.resolve(state);
      if (cmd === "app_plan_open_paths")
        return Promise.resolve({
          image_paths: [],
          project_paths: [],
          viewer_paths: [],
          batch_lists: [],
          unsupported_paths: [],
          errors: [],
        });
      if (cmd === "project_get") return Promise.resolve(state);
      if (cmd === "jobs_list") return Promise.resolve([]);
      if (cmd === "editor_render_preview")
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "cp_list") return Promise.resolve({ points: [], solution_available: false });
      if (cmd === "grid_inspect") return Promise.resolve({ has_solution: false, rows: [] });
      if (cmd === "seam_constraint_get_overlay")
        return Promise.resolve({
          png_base64: ONE_BY_ONE_PNG,
          width: 2048,
          height: 1024,
          constraints_present: false,
        });
      if (cmd === "mask_suggest_semantic_plugin_ids") return Promise.resolve([]);
      if (cmd === "load_image_preview")
        return Promise.resolve({
          png_base64: ONE_BY_ONE_PNG,
          original_width: 8,
          original_height: 8,
          preview_width: 8,
          preview_height: 8,
        });
      if (cmd === "mask_get_overlay")
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 8, height: 8 });
      const handler = extra[cmd];
      if (handler) return handler(args ?? {});
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
  }

  async function openSeamTool(
    state: ProjectStateResponse,
    extra?: Record<string, (args: Record<string, unknown>) => unknown>,
  ) {
    mockApp(state, extra);
    renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "Panorama Editor" }));
    const peWindow = await screen.findByTestId("panorama-editor-window");
    fireEvent.click(within(peWindow).getByRole("button", { name: "Seam tool" }));
    return peWindow;
  }

  it("wires a committed stroke to seam_constraint_apply_stroke and requests the re-solve settle frame", async () => {
    const state = peState();
    let strokeArgs: Record<string, unknown> | null = null;
    const peWindow = await openSeamTool(state, {
      seam_constraint_apply_stroke: (args) => {
        strokeArgs = args;
        return state;
      },
    });

    // Entering the tool opens the seam section and switches to the seams
    // display (constrain what you see).
    expect(within(peWindow).getByTestId("pe-section-seam")).toBeTruthy();

    // Paint through the engine (the same gesture path the canvas drives;
    // the engine is exposed through the documented CI readback seam).
    const engine: PeEngine = (window as unknown as { __peEngine?: PeEngine | null }).__peEngine!;
    expect(engine).toBeTruthy();
    engine.onPointerDown({
      button: 0,
      x: 60,
      y: 60,
      shift: false,
      tool: "seam",
      seam: { imageId: 0, erase: false, radius: 24 },
    });
    engine.onPointerMove(80, 70);
    engine.onPointerUp();

    await waitFor(() => expect(strokeArgs).not.toBeNull());
    expect(strokeArgs!.image_id).toBe(0);
    expect(strokeArgs!.erase).toBe(false);
    expect(strokeArgs!.radius).toBe(24);
    expect(strokeArgs!.canvas_width).toBe(2048);
    expect(strokeArgs!.canvas_height).toBe(1024);
    expect(Array.isArray(strokeArgs!.dabs)).toBe(true);

    // E3 re-solve visibility: the committed stroke requests a settle frame
    // (which carries the re-solved seam from the invalidated seam cache).
    await waitFor(() => {
      expect(invokeMock.mock.calls.some(([cmd]) => cmd === "editor_render_preview")).toBe(true);
    });
  });

  it("guards painting while seam finding is off and enables it on request", async () => {
    const onState = peState({ photometric: { seam: "on", seam_mode: "graphcut" } as never });
    const offState = peState({ photometric: { seam: "off", seam_mode: "graphcut" } as never });
    const peWindow = await openSeamTool(offState, {
      project_set_photometric: () => onState,
    });

    const guard = within(peWindow).getByTestId("pe-seam-guard");
    expect(guard.textContent).toContain("Seam finding is off");
    fireEvent.click(within(guard).getByRole("button", { name: "Enable seam finding" }));

    await waitFor(() => {
      const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
      expect(calls).toHaveLength(1);
      const settings = (calls[0][1] as { settings: { seam: string } }).settings;
      expect(settings.seam).toBe("on");
    });
  });

  it("shows the simple-mode guard: constraints require the optimum finder", async () => {
    const simpleState = peState({ photometric: { seam: "on", seam_mode: "simple" } as never });
    const peWindow = await openSeamTool(simpleState);
    expect(within(peWindow).getByTestId("pe-seam-guard").textContent).toContain(
      "optimum seam mode",
    );
  });
});

describe("PeOverlays constraint layer (E2)", () => {
  it("draws the constraint raster as an affine-placed SVG image with pending dabs", () => {
    const host = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const renderer = new PeOverlayRenderer();
    renderer.attach(host as unknown as SVGSVGElement);

    const canvas = document.createElement("canvas");
    Object.defineProperty(canvas, "clientWidth", { value: 800, configurable: true });
    Object.defineProperty(canvas, "clientHeight", { value: 400, configurable: true });
    const stub = {
      canvasElement: canvas,
      scene: { view: { baseW: 2048, baseH: 1024, projection: "spherical" } },
      worldToCanvasUvPublic: () => null,
      baseCanvasAffine: () => [0.390625, 0, 0, 0.390625, 0, 0] as const,
      // Wrap copies: the stub view is unpolarized/unpanned — only the
      // primary tile.
      baseWrapCopyOffsets: () => [[0, 0]] as Array<[number, number]>,
      cropRectToCanvas: () => null,
      getImage: () => null,
    };
    renderer.render(stub as unknown as PeEngine, {
      project: null,
      showGrid: false,
      gridDensity: 3,
      showHorizon: false,
      showMarkers: false,
      showOutlines: false,
      showCropRect: false,
      lineMode: "none",
      showControlPoints: false,
      constraintOverlay: { url: "blob:constraint-png", width: 2048, height: 1024 },
      pendingSeamStroke: {
        imageId: 1,
        erase: false,
        radius: 24,
        dabs: [
          { x: 100, y: 50 },
          { x: 200, y: 100 },
        ],
      },
    });

    const image = host.querySelector('[data-testid="pe-overlay-constraints"]');
    expect(image).not.toBeNull();
    expect(image!.getAttribute("href")).toBe("blob:constraint-png");
    // matrix(a b c d e f): the affine from the stub engine (0.5x scale).
    expect(image!.getAttribute("transform")).toBe("matrix(0.390625 0 0 0.390625 0 0)");

    const pending = host.querySelector('[data-testid="pe-overlay-seam-pending"]');
    expect(pending).not.toBeNull();
    const dabs = pending!.querySelectorAll("circle");
    expect(dabs).toHaveLength(2);
    // The first dab lands at the affine-mapped position (100, 50) * 0.390625.
    expect(dabs[0].getAttribute("cx")).toBe("39.1");
    expect(dabs[0].getAttribute("cy")).toBe("19.5");
  });

  it("draws wrapped copies of the seam raster and places panned dabs at their on-canvas tile", () => {
    const host = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    const renderer = new PeOverlayRenderer();
    renderer.attach(host as unknown as SVGSVGElement);

    const canvas = document.createElement("canvas");
    Object.defineProperty(canvas, "clientWidth", { value: 800, configurable: true });
    Object.defineProperty(canvas, "clientHeight", { value: 400, configurable: true });
    // Panned wrapping view: the primary base tile sits 300px off-canvas left;
    // the wrap copy at +800px (one base width) covers the canvas.
    const stub = {
      canvasElement: canvas,
      scene: { view: { baseW: 2048, baseH: 1024, projection: "spherical" } },
      worldToCanvasUvPublic: () => null,
      baseCanvasAffine: () => [0.390625, 0, 0, 0.390625, -300, 0] as const,
      baseWrapCopyOffsets: () =>
        [
          [0, 0],
          [800, 0],
        ] as Array<[number, number]>,
      cropRectToCanvas: () => null,
      getImage: () => null,
    };
    renderer.render(stub as unknown as PeEngine, {
      project: null,
      showGrid: false,
      gridDensity: 3,
      showHorizon: false,
      showMarkers: false,
      showOutlines: false,
      showCropRect: false,
      lineMode: "none",
      showControlPoints: false,
      constraintOverlay: { url: "blob:constraint-png", width: 2048, height: 1024 },
      pendingSeamStroke: {
        imageId: 1,
        erase: false,
        radius: 24,
        dabs: [{ x: 100, y: 50 }],
      },
    });

    // The raster tiles twice (primary off-canvas + the on-canvas wrap copy).
    const images = host.querySelectorAll('[data-testid="pe-overlay-constraints"]');
    expect(images).toHaveLength(2);
    expect(images[0].getAttribute("transform")).toBe("matrix(0.390625 0 0 0.390625 -300 0)");
    expect(images[1].getAttribute("transform")).toBe("matrix(0.390625 0 0 0.390625 500 0)");

    // The dab's primary position (39.1 - 300 = -260.9) is off-canvas and
    // suppressed; the wrap copy (539.1) — where the user painted — is drawn.
    const pending = host.querySelector('[data-testid="pe-overlay-seam-pending"]');
    expect(pending).not.toBeNull();
    const dabs = pending!.querySelectorAll("circle");
    expect(dabs).toHaveLength(1);
    expect(dabs[0].getAttribute("cx")).toBe("539.1");
  });
});
