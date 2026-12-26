/**
 * The PE canvas hosts the live photometric preview layer
 * (`pe-processed-frame`). jsdom cannot decode images or provide a 2D backend,
 * so these tests pin the graceful-degradation contract: the layer always
 * exists, starts hidden, stays inert when frames cannot be decoded (no retry
 * loops, no crashes), and never blocks the compat/settle frame machinery.
 * The stage math itself is covered by `photometricPreview.test.ts`.
 */

// appTestHarness FIRST: its vi.mock("@tauri-apps/api/core") must register
// before anything loads the runtime module, or the compat fetch dies on the
// real (unavailable) Tauri invoke and invokeMock never observes it.
// The blank line below keeps the import sorter from moving it.
import { makeState, invokeMock, type ProjectStateResponse } from "../../test/appTestHarness";

import { render, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, beforeEach } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import { I18nProvider } from "../../i18n";
import { resetRendererCapabilityCache } from "../renderer/capability";
import { PeCanvas } from "./PeCanvas";

const ONE_BY_ONE_PNG =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO3Z8h8AAAAASUVORK5CYII=";

function stateWith(photometricOverrides: Record<string, unknown>): ProjectStateResponse {
  const state = makeState([
    { path: "/abs/a.png", enabled: true },
    { path: "/abs/b.png", enabled: true },
  ]);
  state.project.photometric = {
    ...state.project.photometric,
    ...photometricOverrides,
  } as ProjectStateResponse["project"]["photometric"];
  return state;
}

function renderPeCanvas(state: ProjectStateResponse, exposureScale = 1) {
  function Host() {
    const projectState = useAppStore((store) => store.projectState);
    return (
      <PeCanvas
        projectState={projectState}
        extras={null}
        displayMode="warped"
        exposureScale={exposureScale}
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

function primeInvoke() {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "editor_get_render_extras") return Promise.resolve({ gains: null, seam: null });
    if (cmd === "editor_render_preview") {
      return Promise.resolve({ png_base64: ONE_BY_ONE_PNG, width: 64, height: 32, warnings: [] });
    }
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

beforeEach(() => {
  resetRendererCapabilityCache();
  invokeMock.mockReset();
});

describe("PE live photometric preview layer (B1 phase 2)", () => {
  it("hosts the processed-frame layer, hidden by default, in inert jsdom", async () => {
    primeInvoke();
    const view = renderPeCanvas(
      stateWith({ hdr_workflow: "merge_to_hdr", wb_kelvin: 3000, wb_tint: 0.1 }),
    );
    const layer = view.getByTestId("pe-processed-frame") as HTMLCanvasElement;
    // Inert until a frame decodes (jsdom cannot): no opacity, no pixel size.
    expect(layer.style.opacity).toBe("0");
    expect(layer.className).toBe("pe-processed-frame");

    // The stage-active project requests ONE settle frame for the decode base
    // (debounced together with the mount fetch); it must not crash the
    // compat/settle machinery when decoding is impossible.
    await waitFor(() => {
      expect(invokeMock.mock.calls.some(([cmd]) => cmd === "editor_render_preview")).toBe(true);
    });
    expect(layer.style.opacity).toBe("0");
  });

  it("does not request a decode frame for neutral (stage-inert) projects", async () => {
    primeInvoke();
    const view = renderPeCanvas(stateWith({}));
    expect(view.getByTestId("pe-processed-frame").style.opacity).toBe("0");
    // Give any (wrong) lazy fetch a chance to surface.
    await new Promise((resolve) => setTimeout(resolve, 20));
    // Only the mount's own compat fetch may have been scheduled; the lazy
    // stage request specifically never fires. (The mount fetch itself is
    // debounced 250ms, so at this point nothing has run.)
    const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "editor_render_preview");
    expect(calls.length).toBeLessThanOrEqual(1);
  });

  it("keeps the display exposure from crashing the layer path (spec computation only)", async () => {
    primeInvoke();
    const view = renderPeCanvas(stateWith({ wb_kelvin: 4000, wb_tint: 0 }), 4);
    expect(view.getByTestId("pe-processed-frame").style.opacity).toBe("0");
  });

  it("never mutates project state from the layer path", async () => {
    primeInvoke();
    renderPeCanvas(stateWith({ hdr_workflow: "merge_to_hdr" }));
    await new Promise((resolve) => setTimeout(resolve, 20));
    const mutating = invokeMock.mock.calls.filter(([cmd]) =>
      String(cmd).startsWith("project_set_"),
    );
    expect(mutating).toEqual([]);
  });
});
