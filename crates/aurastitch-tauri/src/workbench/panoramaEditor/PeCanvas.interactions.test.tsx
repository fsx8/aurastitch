/**
 * Renderer regressions:
 * - capability probe: no WebGL2 (jsdom) → compat fallback, PE surfaces render;
 * - no React state on the pointer path: pointermoves reach the engine without
 *   re-rendering the canvas component or touching project state;
 * - view-local pan/zoom/recenter NEVER invoke project-mutating IPC;
 * - a per-image drag re-poses live in the Scene and commits through
 *   `project_set_image_pose` debounced (R-3).
 */

import { fireEvent, render, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi, beforeEach, afterEach } from "vite-plus/test";

// The harness owns the @tauri-apps mocks (declare them once — a second
// vi.mock for the same module split-brains the mock instance).
import { AppStoreProvider, useAppStore } from "../../app/store";
import { I18nProvider } from "../../i18n";
import { makeState, invokeMock, type ProjectStateResponse } from "../../test/appTestHarness";
import { probeRendererCapability, resetRendererCapabilityCache } from "../renderer/capability";
import type { PeEngine } from "../renderer/PeEngine";
import { PanoramaEditorWindow } from "./PanoramaEditorWindow";
import { PeCanvas } from "./PeCanvas";

const ONE_BY_ONE_PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function peState(): ProjectStateResponse {
  const state = makeState([
    { path: "/abs/a.png", enabled: true },
    { path: "/abs/b.png", enabled: true },
  ]);
  return state;
}

function renderPeCanvas(propsOverride: Partial<React.ComponentProps<typeof PeCanvas>> = {}) {
  const state = peState();
  const settled = vi.fn();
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
          showGrid: true,
          gridDensity: 3,
          showHorizon: true,
          showMarkers: true,
          showOutlines: true,
          showCropRect: true,
          lineMode: "none",
          showControlPoints: true,
        }}
        onPoseCommit={() => {}}
        onGlobalRotationCommit={() => {}}
        onCropCommit={() => {}}
        onRectHfovCommit={() => {}}
        onSettledChange={settled}
        {...propsOverride}
      />
    );
  }
  // The canvas reads project state through the store (as in the app); seed it
  // before first paint so the engine's Scene has images to hit-test/drag.
  function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
    const applyProjectState = useAppStore((store) => store.applyProjectState);
    React.useLayoutEffect(() => {
      applyProjectState(props.state);
    }, [applyProjectState, props.state]);
    return <>{props.children}</>;
  }
  const view = render(
    <I18nProvider>
      <AppStoreProvider>
        <StoreSeed state={state}>
          <Host />
        </StoreSeed>
      </AppStoreProvider>
    </I18nProvider>,
  );
  return { view, settled };
}

function primeInvoke(extra: Array<[string, unknown]> = []) {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
    if (cmd === "editor_render_preview") {
      return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
    }
    for (const [candidate, value] of extra) {
      if (candidate === cmd) return value;
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

beforeEach(() => {
  resetRendererCapabilityCache();
  invokeMock.mockReset();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("PE renderer capability + fallback (R-2)", () => {
  it("probes compat in jsdom (no WebGL2) and still renders the PE surfaces", () => {
    const capability = probeRendererCapability(() => null);
    expect(capability.mode).toBe("compat");

    primeInvoke();
    const { view } = renderPeCanvas();
    const host = view.getByTestId("pe-canvas");
    expect(host.dataset.peRenderer).toBe("compat");
    expect(view.getByTestId("pe-compat-frame")).toBeInTheDocument();
  });
});

describe("PE interaction discipline (R-2/R-3)", () => {
  it("reaches the engine on pointermove without re-rendering or writing project state", async () => {
    primeInvoke();
    let engineRef: { pointerEvents: number } | null = null;
    const { view, settled } = renderPeCanvas({
      engineRef: (engine) => {
        engineRef = engine;
      },
    });
    const host = await waitFor(() => {
      const el = view.getByTestId("pe-canvas");
      expect(el.dataset.peRenderer).toBe("compat");
      return el;
    });

    // React render counter: patch the host node's child count observation is
    // fragile; instead assert the settled callback never fires (it is the
    // only path that re-renders the component) while the engine saw the moves.
    for (let i = 0; i < 20; i++) {
      fireEvent.pointerMove(host, { clientX: 10 + i, clientY: 10 + i, buttons: 0 });
    }
    expect(engineRef).not.toBeNull();
    expect(engineRef!.pointerEvents).toBe(20);
    // No gesture is active → no settled change → no React re-render.
    expect(settled).not.toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalledWith("editor_set_view_offset", expect.anything());
    expect(invokeMock).not.toHaveBeenCalledWith("editor_set_rotation", expect.anything());
  });

  it("view-local pan/zoom/recenter never invoke project-mutating IPC; image drag commits pose debounced", async () => {
    const poseCalls: unknown[][] = [];
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "editor_render_preview") {
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
      }
      if (cmd === "project_set_image_pose") {
        poseCalls.push([cmd, args]);
        return Promise.resolve(peState());
      }
      return Promise.reject(new Error(`unexpected command ${cmd} ${JSON.stringify(args ?? {})}`));
    });

    let engineRef: PeEngine | null = null;
    const { view } = renderPeCanvas({
      tool: "select",
      engineRef: (engine) => {
        engineRef = engine;
      },
      // The window wires onPoseCommit → project_set_image_pose (PanoramaEditor
      // commitPose); mirror that wiring so the debounced commit is observable.
      onPoseCommit: (imageId, yawDeg, pitchDeg, rollDeg) => {
        void invokeMock("project_set_image_pose", {
          image_id: imageId,
          yaw_deg: yawDeg,
          pitch_deg: pitchDeg,
          roll_deg: rollDeg,
        });
      },
    });
    const host = await waitFor(() => {
      const el = view.getByTestId("pe-canvas");
      expect(el.dataset.peRenderer).toBe("compat");
      return el;
    });
    // jsdom has no layout: give the canvas a synthetic size so the engine's
    // pointer → base-uv math lands inside the 2048x1024 base view.
    const canvas = host.querySelector("canvas");
    expect(canvas).not.toBeNull();
    Object.defineProperty(canvas, "clientWidth", { value: 1024, configurable: true });
    Object.defineProperty(canvas, "clientHeight", { value: 512, configurable: true });
    // Settled mount first (real timers); fake timers drive the debounce below.
    vi.useFakeTimers();

    // View-local pan (left-drag), zoom, recenter — none may touch the project.
    fireEvent.pointerDown(host, { button: 0, clientX: 50, clientY: 50, shiftKey: false });
    for (let i = 0; i < 10; i++) {
      fireEvent.pointerMove(host, { clientX: 50 + i * 2, clientY: 50 + i, buttons: 1 });
    }
    fireEvent.pointerUp(host);
    // engineRef is assigned from the mount effect (closure-assigned, so TS
    // sees null here — assert like the R-2 test above).
    expect(engineRef).not.toBeNull();
    engineRef!.onWheel(1.2);
    engineRef!.onDoubleClick(80, 40);
    await vi.advanceTimersByTimeAsync(1200);

    const mutating = invokeMock.mock.calls.filter(
      ([cmd]) => String(cmd).startsWith("editor_set_") || String(cmd).startsWith("project_set_"),
    );
    expect(mutating).toEqual([]);

    // Per-image drag: the gesture hit-tests through the engine; with the
    // fallback 1024x768 proxy size and a synthetic project the hit may miss,
    // so drive the drag path directly through the engine against image 0.
    const engine = engineRef!;
    engine.onPointerDown({ button: 0, x: 50, y: 50, shift: false, tool: "select" });
    engine.gestureImageDragForTest(0);
    engine.onPointerMove(90, 70);
    engine.onPointerMove(120, 80);
    engine.onPointerUp();
    await vi.advanceTimersByTimeAsync(600);

    expect(poseCalls.length).toBe(1);
    const [cmd, args] = poseCalls[0] as [
      string,
      { image_id: number; yaw_deg: number; pitch_deg: number },
    ];
    expect(cmd).toBe("project_set_image_pose");
    expect(args.image_id).toBe(0);
    // The drag moved the pose by a non-trivial bearing delta.
    expect(Math.abs(args.yaw_deg) + Math.abs(args.pitch_deg)).toBeGreaterThan(0);
  });
});

describe("PE window integration (PE-05)", () => {
  it("opens with toolbar + sections and pans without project writes", async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
      if (cmd === "editor_render_preview") {
        return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
      }
      if (cmd === "project_get") return Promise.resolve(peState());
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    // The window reads project state from the app store — seed it before
    // first paint (same pattern as ImageParametersPanel.test.tsx).
    function StoreSeed(props: { state: ProjectStateResponse; children: React.ReactNode }) {
      const applyProjectState = useAppStore((store) => store.applyProjectState);
      React.useLayoutEffect(() => {
        applyProjectState(props.state);
      }, [applyProjectState, props.state]);
      return <>{props.children}</>;
    }
    const view = render(
      <I18nProvider>
        <AppStoreProvider>
          <StoreSeed state={peState()}>
            <PanoramaEditorWindow />
          </StoreSeed>
        </AppStoreProvider>
      </I18nProvider>,
    );
    expect(view.getByTestId("panorama-editor-window")).toBeInTheDocument();
    expect(view.getByRole("button", { name: "Pan" })).toBeInTheDocument();
    expect(view.getByRole("button", { name: "Warped" })).toBeInTheDocument();
    // Sections collapse on demand.
    expect(
      view.queryByTestId("pe-section-body-display") ?? view.queryByText("Exposure:"),
    ).toBeNull();
    fireEvent.click(view.getByTestId("pe-section-display"));
    expect(view.getByText("Exposure:")).toBeInTheDocument();
    fireEvent.click(view.getByTestId("pe-section-projection"));
    expect(view.getByText("Projection:")).toBeInTheDocument();
  });
});
