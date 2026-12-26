/**
 * Photometric PE sections (phase 1, project-bound):
 * - the section headers render enable dots reflecting the real
 *   render gates (hdr_workflow / exposure_fusion / manual white balance);
 * - toggles and value edits dispatch `project_set_photometric` with the
 *   right field (read-modify-write over the full photometric settings);
 * - disabled sections gray their controls (WB automatic), and the
 *   display-parity placeholders (Brightness / Boost shadows / Reduce lights
 *   / Auto boost / Compression) stay inert — they must never write state.
 *
 * Rendered through `PeSections` directly (plain props + I18nProvider); no
 * app shell needed because none of these sections touch the zustand store.
 */

import { fireEvent, render, waitFor, within } from "@testing-library/react";
import React from "react";
import { describe, expect, it, beforeEach } from "vite-plus/test";
import type { ProjectStateResponse } from "../../app/types";
import { I18nProvider } from "../../i18n";
import { invokeMock, makeState } from "../../test/appTestHarness";
import { PeSections } from "./PeSections";

function makePhotometricState(photometricOverrides: Record<string, unknown>): ProjectStateResponse {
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

function primeSetPhotometric(response: ProjectStateResponse) {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "project_set_photometric") return Promise.resolve(response);
    return Promise.reject(new Error(`unexpected command ${cmd}`));
  });
}

function renderSections(
  activeId: string | null,
  state: ProjectStateResponse,
  options?: {
    onPhotometricDraftChange?: (photometric: unknown) => void;
  },
) {
  const applied: ProjectStateResponse[] = [];
  const errors: string[] = [];
  const view = render(
    <I18nProvider>
      <PeSections
        projectState={state}
        activeSection={activeId as never}
        onSelectSection={() => {}}
        exposureEv={0}
        onExposureEv={() => {}}
        onApplyState={(next) => applied.push(next)}
        onError={(message) => errors.push(message)}
        numericalFocusToken={0}
        onPhotometricDraftChange={options?.onPhotometricDraftChange as never}
      />
    </I18nProvider>,
  );
  return { view, applied, errors };
}

/** The settings payload of the single `project_set_photometric` invoke. */
async function lastPhotometricSettings(): Promise<Record<string, unknown>> {
  await waitFor(() => {
    expect(invokeMock.mock.calls.some(([cmd]) => cmd === "project_set_photometric")).toBe(true);
  });
  const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
  expect(calls).toHaveLength(1);
  return (calls[0][1] as { settings: Record<string, unknown> }).settings;
}

function commitNumberField(view: ReturnType<typeof render>, title: string, text: string) {
  const input = view.getByTitle(title) as HTMLInputElement;
  fireEvent.focus(input);
  fireEvent.change(input, { target: { value: text } });
  fireEvent.keyDown(input, { key: "Enter" });
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe("PE section order + enable dots", () => {
  it("places the photometric sections between Numerical transform and Post Process", () => {
    const { view } = renderSections(null, makePhotometricState({}));
    const headers = Array.from(
      view.getByTestId("pe-sidebar").querySelectorAll("button.pe-section-header"),
    ).map((header) => header.getAttribute("data-testid"));
    expect(headers).toEqual([
      "pe-section-display",
      "pe-section-projection",
      "pe-section-blending",
      "pe-section-numerical_transform",
      "pe-section-tone_mapping",
      "pe-section-exposure_fusion",
      "pe-section-white_balance",
      "pe-section-post_process",
      "pe-section-aurastitch",
      "pe-section-seam",
    ]);
  });

  it("dots reflect the render gates: off by default, on per active setting", () => {
    const off = makePhotometricState({ wb_kelvin: 0, wb_tint: 0 });
    const { view } = renderSections(null, off);
    const dotOn = (id: string) =>
      view.getByTestId(`pe-section-dot-${id}`).classList.contains("pe-section-dot-on");
    // Fresh project: no HDR workflow, no fusion, neutral white balance.
    expect(dotOn("tone_mapping")).toBe(false);
    expect(dotOn("exposure_fusion")).toBe(false);
    expect(dotOn("white_balance")).toBe(false);
  });

  it("dots turn on for merge_to_hdr, fusion flags and manual white balance", () => {
    const on = makePhotometricState({
      hdr_workflow: "merge_to_hdr",
      exposure_fusion: true,
      wb_kelvin: 5002,
      wb_tint: 0.1,
    });
    const { view } = renderSections(null, on);
    const dotOn = (id: string) =>
      view.getByTestId(`pe-section-dot-${id}`).classList.contains("pe-section-dot-on");
    expect(dotOn("tone_mapping")).toBe(true);
    expect(dotOn("exposure_fusion")).toBe(true);
    expect(dotOn("white_balance")).toBe(true);
  });

  it("exposure fusion dot also lights for the HDR exposure-fusion workflow", () => {
    const { view } = renderSections(
      null,
      makePhotometricState({ hdr_workflow: "exposure_fusion", exposure_fusion: false }),
    );
    expect(
      view.getByTestId("pe-section-dot-exposure_fusion").classList.contains("pe-section-dot-on"),
    ).toBe(true);
  });

  it("Blending dot tracks the Find-optimum-seams gate (photometric.seam)", () => {
    // Two renders in one test: query each through its own container
    // (testing-library queries default to document.body).
    const on = renderSections(null, makePhotometricState({ seam: "on" }));
    expect(
      within(on.view.container)
        .getByTestId("pe-section-dot-blending")
        .classList.contains("pe-section-dot-on"),
    ).toBe(true);
    const off = renderSections(null, makePhotometricState({ seam: "off" }));
    expect(
      within(off.view.container)
        .getByTestId("pe-section-dot-blending")
        .classList.contains("pe-section-dot-on"),
    ).toBe(false);
  });
});

describe("Blending section (Find optimum seams)", () => {
  it("checkbox reflects photometric.seam; toggling dispatches the seam field", async () => {
    const on = makePhotometricState({ seam: "on", seam_mode: "graphcut" });
    primeSetPhotometric(on);
    const { view, applied } = renderSections("blending", on);

    const checkbox = view.getByRole("checkbox", {
      name: "Find optimum seams",
    }) as HTMLInputElement;
    expect(checkbox.checked).toBe(true);

    // Off: dispatches seam "off" (read-modify-write keeps the rest).
    fireEvent.click(checkbox);
    const settings = await lastPhotometricSettings();
    expect(settings.seam).toBe("off");
    expect(settings.seam_mode).toBe("graphcut");
    await waitFor(() => expect(applied).toHaveLength(1));

    // On from an off project: dispatches seam "on".
    const off = makePhotometricState({ seam: "off" });
    primeSetPhotometric(off);
    invokeMock.mock.calls.length = 0;
    const { view: view2 } = renderSections("blending", off);
    const scope2 = within(view2.container);
    const checkbox2 = scope2.getByRole("checkbox", {
      name: "Find optimum seams",
    }) as HTMLInputElement;
    expect(checkbox2.checked).toBe(false);
    fireEvent.click(checkbox2);
    const settings2 = await lastPhotometricSettings();
    expect(settings2.seam).toBe("on");
  });

  it("discloses that Blend Priority governs the crossfade while seam finding is off", () => {
    const { view } = renderSections("blending", makePhotometricState({ seam: "off" }));
    expect(view.getByTestId("pe-blending-seamfinding-note").textContent).toContain(
      "Blend Priority",
    );
  });
});

describe("White balance section", () => {
  it("manual kelvin/tint enables the controls and lights the dot; editing dispatches wb_kelvin", async () => {
    const state = makePhotometricState({ wb_kelvin: 5002, wb_tint: 0.1 });
    primeSetPhotometric(state);
    const { view, applied } = renderSections("white_balance", state);

    const automatic = view.getByRole("checkbox", { name: "Automatic" }) as HTMLInputElement;
    expect(automatic.checked).toBe(false);
    expect(
      (view.getByTitle("Color temperature in Kelvin (1000-40000).") as HTMLInputElement).disabled,
    ).toBe(false);
    expect((view.getByTitle("Green-magenta tint (-1 to 1).") as HTMLInputElement).disabled).toBe(
      false,
    );

    commitNumberField(view, "Color temperature in Kelvin (1000-40000).", "6100");
    const settings = await lastPhotometricSettings();
    expect(settings.wb_kelvin).toBe(6100);
    // Read-modify-write: untouched photometric fields ride along.
    expect(settings.wb_tint).toBe(0.1);
    expect(settings.seam).toBe("on");
    await waitFor(() => expect(applied).toHaveLength(1));
  });

  it("Automatic reflects As shot, disables the manual controls and restores source colors on check", async () => {
    const state = makePhotometricState({ wb_kelvin: 0, wb_tint: 0 });
    primeSetPhotometric(state);
    const { view } = renderSections("white_balance", state);

    const automatic = view.getByRole("checkbox", { name: "Automatic" }) as HTMLInputElement;
    expect(automatic.checked).toBe(true);
    expect(
      (view.getByTitle("Color temperature in Kelvin (1000-40000).") as HTMLInputElement).disabled,
    ).toBe(true);
    expect((view.getByTitle("Green-magenta tint (-1 to 1).") as HTMLInputElement).disabled).toBe(
      true,
    );

    const manual = makePhotometricState({ wb_kelvin: 5500, wb_tint: 0 });
    const { view: view3 } = renderSections("white_balance", manual);
    const scope3 = within(view3.container);
    expect((scope3.getByRole("checkbox", { name: "Automatic" }) as HTMLInputElement).checked).toBe(
      false,
    );
    primeSetPhotometric(manual);
    invokeMock.mock.calls.length = 0;
    fireEvent.click(scope3.getByRole("checkbox", { name: "Automatic" }));
    const settings = await lastPhotometricSettings();
    expect(settings.wb_kelvin).toBe(0);
    expect(settings.wb_tint).toBe(0);
  });

  it("unchecking Automatic enables manual editing with a valid temperature", async () => {
    const state = makePhotometricState({ wb_kelvin: 0, wb_tint: 0 });
    primeSetPhotometric(state);
    const { view } = renderSections("white_balance", state);
    expect((view.getByRole("checkbox", { name: "Automatic" }) as HTMLInputElement).checked).toBe(
      true,
    );
    fireEvent.click(view.getByRole("checkbox", { name: "Automatic" }));
    const settings = await lastPhotometricSettings();
    expect(settings.wb_kelvin).toBe(5500);
  });

  it("tint edits on manual white balance dispatch wb_tint", async () => {
    const state = makePhotometricState({ wb_kelvin: 5002, wb_tint: 0.1 });
    primeSetPhotometric(state);
    const { view } = renderSections("white_balance", state);

    commitNumberField(view, "Green-magenta tint (-1 to 1).", "0.35");
    const settings = await lastPhotometricSettings();
    expect(settings.wb_tint).toBe(0.35);
    expect(settings.wb_kelvin).toBe(5002);
  });
});

describe("Tone mapping section", () => {
  it("Apply toggle dispatches merge_to_hdr (+ materialized tonemap) and off dispatches none", async () => {
    const state = makePhotometricState({});
    primeSetPhotometric(state);
    const { view } = renderSections("tone_mapping", state);

    const apply = view.getByRole("checkbox", { name: "Apply tone mapping" }) as HTMLInputElement;
    expect(apply.checked).toBe(false);
    fireEvent.click(apply);
    const settings = await lastPhotometricSettings();
    expect(settings.hdr_workflow).toBe("merge_to_hdr");
    // The tonemap object materializes so the operator control reads stored
    // state instead of a display fallback.
    expect((settings.tonemap as Record<string, unknown>).operator).toBe("classic");

    // Back on: workflow off. (Second render — scope queries to its container;
    // RTL queries default to the shared document.body.)
    const offState = makePhotometricState({ hdr_workflow: "merge_to_hdr" });
    const { view: view2 } = renderSections("tone_mapping", offState);
    const scope2 = within(view2.container);
    const apply2 = scope2.getByRole("checkbox", { name: "Apply tone mapping" }) as HTMLInputElement;
    expect(apply2.checked).toBe(true);
    primeSetPhotometric(offState);
    invokeMock.mock.calls.length = 0;
    fireEvent.click(apply2);
    await waitFor(() => {
      expect(invokeMock.mock.calls.some(([cmd]) => cmd === "project_set_photometric")).toBe(true);
    });
    const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
    const offSettings = (calls[calls.length - 1][1] as { settings: Record<string, unknown> })
      .settings;
    expect(offSettings.hdr_workflow).toBe("none");
  });

  it("renders grayed placeholders that never write state", () => {
    const { view } = renderSections("tone_mapping", makePhotometricState({}));
    // Three placeholder rows (Brightness, Boost shadows, Reduce lights).
    const placeholders = view.getAllByTestId("pe-placeholder-row");
    expect(placeholders).toHaveLength(3);
    for (const row of placeholders) {
      expect((row.querySelector('input[type="range"]') as HTMLInputElement).disabled).toBe(true);
      expect((row.querySelector("input.pt-input") as HTMLInputElement).disabled).toBe(true);
    }
    const autoBoost = view.getByRole("checkbox", {
      name: "Auto boost / reduce",
    }) as HTMLInputElement;
    expect(autoBoost.disabled).toBe(true);
    expect(autoBoost.checked).toBe(true);
    const compression = view.getByRole("slider", { name: "Compression:" }) as HTMLInputElement;
    expect(compression.disabled).toBe(true);
    expect(compression.value).toBe("0.15");
    // Brightness placeholder shows its default.
    const brightness = placeholders[0].querySelector("input.pt-input") as HTMLInputElement;
    expect(brightness.value).toBe("0.45");
  });

  it("operator dropdown writes tonemap.operator", async () => {
    const state = makePhotometricState({
      hdr_workflow: "merge_to_hdr",
      tonemap: {
        exposure: 0,
        contrast: 0,
        saturation: 1,
        gamma: 1,
        operator: "classic",
        white_point: 4,
      },
    });
    primeSetPhotometric(state);
    const { view } = renderSections("tone_mapping", state);

    const select = view.getByRole("combobox") as HTMLSelectElement;
    expect(select.value).toBe("classic");
    fireEvent.change(select, { target: { value: "filmic_hable" } });
    const settings = await lastPhotometricSettings();
    expect((settings.tonemap as Record<string, unknown>).operator).toBe("filmic_hable");
  });
});

describe("live-preview disclosures", () => {
  it("tone mapping discloses the live operator/param preview over the last engine frame", () => {
    const { view } = renderSections("tone_mapping", makePhotometricState({}));
    const body = view.getByTestId("pe-tonemap-section").textContent ?? "";
    expect(body).toContain(
      "Operator and param changes preview live over the last engine preview frame",
    );
    // The grayed display-parity placeholders keep their honest disclosure.
    expect(body).toContain("Grayed controls have no engine setting yet");
    // No section still claims the canvas cannot preview tone mapping.
    expect(body).not.toContain("does not preview it yet");
  });

  it("white balance discloses the exact live gain delta", () => {
    const { view } = renderSections("white_balance", makePhotometricState({}));
    const body = view.getByTestId("pe-white-balance-section").textContent ?? "";
    expect(body).toContain("Temperature and tint preview live over the last engine preview frame");
    expect(body).not.toContain("does not preview it yet");
  });

  it("exposure fusion stays honestly render-only (deliberately preview-inert)", () => {
    const { view } = renderSections("exposure_fusion", makePhotometricState({}));
    const body = view.getByTestId("pe-exposure-fusion-section").textContent ?? "";
    expect(body).toContain(
      "Applies at the next render; the Panorama Editor canvas does not preview it yet.",
    );
  });
});

describe("Exposure fusion section", () => {
  it("Apply toggle dispatches photometric.exposure_fusion", async () => {
    const state = makePhotometricState({});
    primeSetPhotometric(state);
    const { view } = renderSections("exposure_fusion", state);

    const apply = view.getByRole("checkbox", { name: "Apply Exposure Fusion" }) as HTMLInputElement;
    expect(apply.checked).toBe(false);
    fireEvent.click(apply);
    const settings = await lastPhotometricSettings();
    expect(settings.exposure_fusion).toBe(true);
    // The concurrent auto default rides along untouched.
    expect(settings.exposure_fusion_auto).toBeUndefined();
  });

  it("binds Sigma to exposure_fusion_sigma (display, edit, clamp)", async () => {
    const state = makePhotometricState({ exposure_fusion: true, exposure_fusion_sigma: 0.35 });
    primeSetPhotometric(state);
    const { view } = renderSections("exposure_fusion", state);

    const slider = view.getByRole("slider", { name: "Sigma:" }) as HTMLInputElement;
    expect(slider.value).toBe("0.35");
    const field = view.getByTitle(
      "Strength of the exposure-fusion merge (0.01-1): a low sigma uses only the best-exposed pixels; a higher sigma merges more gradually, slightly reducing contrast.",
    ) as HTMLInputElement;
    expect(field.value).toBe("0.35");

    commitNumberField(
      view,
      "Strength of the exposure-fusion merge (0.01-1): a low sigma uses only the best-exposed pixels; a higher sigma merges more gradually, slightly reducing contrast.",
      "2",
    );
    const settings = await lastPhotometricSettings();
    // Out-of-range input clamps into the validated engine range (0, 1].
    expect(settings.exposure_fusion_sigma).toBe(1);
  });

  it("defaults the sigma display to 0.2 when the project omits the field", () => {
    const { view } = renderSections("exposure_fusion", makePhotometricState({}));
    const slider = view.getByRole("slider", { name: "Sigma:" }) as HTMLInputElement;
    expect(slider.value).toBe("0.2");
  });

  it("Algorithm dropdown offers only the Default variant and writes it back", async () => {
    const state = makePhotometricState({ exposure_fusion: true });
    primeSetPhotometric(state);
    const { view } = renderSections("exposure_fusion", state);

    const select = view.getByRole("combobox") as HTMLSelectElement;
    expect(Array.from(select.options).map((option) => option.value)).toEqual(["default"]);
    expect(select.value).toBe("default");
    fireEvent.change(select, { target: { value: "default" } });
    const settings = await lastPhotometricSettings();
    expect(settings.exposure_fusion_algorithm).toBe("default");
  });

  it("keeps the Brightness / Boost shadows / Reduce lights placeholders inert", () => {
    const { view } = renderSections("exposure_fusion", makePhotometricState({}));
    const placeholders = view.getAllByTestId("pe-placeholder-row");
    expect(placeholders).toHaveLength(3);
    const brightness = placeholders[0].querySelector("input.pt-input") as HTMLInputElement;
    expect(brightness.value).toBe("0.5");
    for (const row of placeholders) {
      expect((row.querySelector('input[type="range"]') as HTMLInputElement).disabled).toBe(true);
    }
  });
});

// ---------------------------------------------------------------------------
// PE range sliders coalesce one gesture
// into ONE backend commit — a 100-tick drag must produce exactly one undo
// entry (one `project_set_photometric` / `editor_set_projection_compression`
// call), never losing the final value, with the live preview riding the
// in-flight draft.
// ---------------------------------------------------------------------------

describe("PE slider gestures commit once", () => {
  /** Simulate one pointer drag on a range input: down → ticks → up. */
  function dragSlider(input: HTMLInputElement, values: string[]): void {
    fireEvent.pointerDown(input);
    for (const value of values) {
      fireEvent.change(input, { target: { value } });
    }
    fireEvent.pointerUp(input);
  }

  it("a 100-tick Temperature drag dispatches ONE project_set_photometric with the final value", async () => {
    const state = makePhotometricState({ wb_kelvin: 5002, wb_tint: 0.1 });
    const committed = makePhotometricState({ wb_kelvin: 5050 + 100 * 50, wb_tint: 0.1 });
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "project_set_photometric") return Promise.resolve(committed);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const drafts: unknown[] = [];
    const { view, applied } = renderSections("white_balance", state, {
      onPhotometricDraftChange: (draft) => drafts.push(draft),
    });

    const slider = view.getByRole("slider", { name: "Temperature:" }) as HTMLInputElement;
    const ticks = Array.from({ length: 100 }, (_, i) => String(5050 + (i + 1) * 50));
    dragSlider(slider, ticks);

    await waitFor(() => {
      expect(
        invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric"),
      ).toHaveLength(1);
    });
    const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
    const settings = (calls[0][1] as { settings: Record<string, unknown> }).settings;
    // The final value commits exactly (never a stale intermediate tick).
    expect(settings.wb_kelvin).toBe(5050 + 100 * 50);
    // Read-modify-write keeps the untouched fields.
    expect(settings.wb_tint).toBe(0.1);
    // The drag reported merged draft photometrics for the live preview, and
    // the drafts carried the clamped pending value (the settle null after
    // the commit resolves is not a draft).
    const valueDrafts = drafts.filter((draft) => draft !== null);
    expect(valueDrafts).toHaveLength(100);
    expect((valueDrafts[99] as { wb_kelvin: number }).wb_kelvin).toBe(5050 + 100 * 50);
    // Exactly one applyState carried the committed final value (the real app
    // re-renders the section with it; this harness only records it).
    await waitFor(() => expect(applied).toHaveLength(1));
    expect(applied[0].project.photometric.wb_kelvin).toBe(5050 + 100 * 50);
    // The draft cleared once the commit resolved (harness props stay at the
    // pre-drag state, so the committed-value fallback shows here).
    await waitFor(() => expect(slider.value).toBe("5002"));
  });

  it("an Escape-cancelled Temperature drag commits nothing", async () => {
    const state = makePhotometricState({ wb_kelvin: 5002, wb_tint: 0.1 });
    const { view } = renderSections("white_balance", state);

    const slider = view.getByRole("slider", { name: "Temperature:" }) as HTMLInputElement;
    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: "12000" } });
    fireEvent.keyDown(slider, { key: "Escape" });
    fireEvent.pointerUp(slider);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(invokeMock.mock.calls.some(([cmd]) => cmd === "project_set_photometric")).toBe(false);
    expect(slider.value).toBe("5002");
  });

  it("blur mid-drag still commits the final Temperature once", async () => {
    const state = makePhotometricState({ wb_kelvin: 5002, wb_tint: 0.1 });
    primeSetPhotometric(state);
    const { view } = renderSections("white_balance", state);

    const slider = view.getByRole("slider", { name: "Temperature:" }) as HTMLInputElement;
    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: "20000" } });
    fireEvent.blur(slider);

    await waitFor(() => {
      expect(
        invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric"),
      ).toHaveLength(1);
    });
    const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
    expect((calls[0][1] as { settings: { wb_kelvin: number } }).settings.wb_kelvin).toBe(20000);
  });

  it("the PostProcess Exposure drag dispatches ONE project_set_photometric with the final tonemap", async () => {
    const state = makePhotometricState({
      hdr_workflow: "merge_to_hdr",
      tonemap: { exposure: 0, contrast: 0, saturation: 1, gamma: 1 },
    });
    primeSetPhotometric(state);
    const { view } = renderSections("post_process", state);

    const slider = view.getByRole("slider", { name: "Post-process exposure" }) as HTMLInputElement;
    // 80 ticks of 0.05 = the slider's max (4.0) — 100 ticks would clamp.
    const ticks = Array.from({ length: 80 }, (_, i) => (0.05 * (i + 1)).toFixed(2));
    dragSlider(slider, ticks);

    await waitFor(() => {
      expect(
        invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric"),
      ).toHaveLength(1);
    });
    const calls = invokeMock.mock.calls.filter(([cmd]) => cmd === "project_set_photometric");
    const settings = (calls[0][1] as { settings: { tonemap: { exposure: number } } }).settings;
    expect(settings.tonemap.exposure).toBeCloseTo(4, 5);
  });

  it("the Projection compression drag dispatches ONE editor_set_projection_compression", async () => {
    const state = makePhotometricState({});
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "editor_set_projection_compression") return Promise.resolve(state);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const { view } = renderSections("projection", state);

    const slider = view.getByRole("slider", { name: "Projection compression" }) as HTMLInputElement;
    const ticks = Array.from({ length: 100 }, (_, i) => (0.01 * (i + 1)).toFixed(2));
    dragSlider(slider, ticks);

    await waitFor(() => {
      expect(
        invokeMock.mock.calls.filter(([cmd]) => cmd === "editor_set_projection_compression"),
      ).toHaveLength(1);
    });
    const calls = invokeMock.mock.calls.filter(
      ([cmd]) => cmd === "editor_set_projection_compression",
    );
    expect((calls[0][1] as { compression: number }).compression).toBeCloseTo(1, 5);
  });
});

// ---------------------------------------------------------------------------
// Photometric read-modify-write race: ALL photometric patches
// serialize on the coalesced-commit chain and merge onto the LATEST project
// photometric — never onto the render snapshot captured when the patch was
// enqueued. The backend wholesale-replaces `project_set_photometric`, so a
// stale merge base silently reverts a concurrent edit.
// ---------------------------------------------------------------------------

describe("photometric patches serialize onto the latest state", () => {
  /** A `project_set_photometric` backend that wholesale-replaces with the
   * received settings (the real IPC contract) but blocks every call until
   * explicitly flushed, in arrival order — so the test controls when each
   * queued patch's IPC resolves. */
  function makeBlockingBackend() {
    const sent: Array<Record<string, unknown>> = [];
    const pending: Array<{
      settings: Record<string, unknown>;
      resolve: (state: ProjectStateResponse) => void;
    }> = [];
    invokeMock.mockImplementation(
      (cmd: string, payload?: { settings: Record<string, unknown> }) => {
        if (cmd !== "project_set_photometric") {
          return Promise.reject(new Error(`unexpected command ${cmd}`));
        }
        const settings = payload!.settings;
        sent.push(settings);
        return new Promise<ProjectStateResponse>((resolve) => {
          pending.push({ settings, resolve });
        });
      },
    );
    return {
      sent,
      flushNext() {
        const next = pending.shift();
        expect(next).toBeDefined();
        // Echo the received settings back (wholesale replace).
        next!.resolve(makePhotometricState(next!.settings));
      },
    };
  }

  it("a queued slider commit does not revert a direct patch that lands while it is pending", async () => {
    // REGRESSION: the old code spread every patch onto the render snapshot
    // captured at enqueue time, so the direct "Apply Exposure Fusion" patch
    // (queued behind an in-flight sigma slider commit) executed against the
    // pre-drag photometric and silently reverted the slider's sigma back to
    // 0.35. This test FAILS against that old spread-from-snapshot code.
    const p0 = makePhotometricState({ exposure_fusion: false, exposure_fusion_sigma: 0.35 });
    const backend = makeBlockingBackend();
    const { view, applied } = renderSections("exposure_fusion", p0);

    // 1. Drag the sigma slider to 0.8 and release: the coalesced commit
    // reaches the (blocked) backend.
    const slider = view.getByRole("slider", { name: "Sigma:" }) as HTMLInputElement;
    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: "0.8" } });
    fireEvent.pointerUp(slider);
    await waitFor(() => expect(backend.sent).toHaveLength(1));
    expect(backend.sent[0].exposure_fusion_sigma).toBe(0.8);

    // 2. While that commit is still in flight, the direct checkbox edit
    // lands. It must queue BEHIND the commit (one serialized chain), so no
    // second invoke can appear until the commit resolves.
    const apply = view.getByRole("checkbox", { name: "Apply Exposure Fusion" }) as HTMLInputElement;
    fireEvent.click(apply);
    expect(backend.sent).toHaveLength(1);

    // 3. The slider commit resolves; the direct patch then executes and must
    // merge onto the commit's applied state (sigma 0.8) — not the stale
    // render snapshot (sigma 0.35).
    backend.flushNext();
    await waitFor(() => expect(backend.sent).toHaveLength(2));
    expect(backend.sent[1].exposure_fusion).toBe(true);
    expect(backend.sent[1].exposure_fusion_sigma).toBe(0.8);

    // 4. Both applied states land (fully drained chain — no cross-test leak).
    backend.flushNext();
    await waitFor(() => expect(applied).toHaveLength(2));
  });

  it("a slider commit executing after a resolved direct edit keeps the edit", async () => {
    // The reverse order: the checkbox patch resolves first; the sigma
    // commit (queued behind it) must not resurrect exposure_fusion: false.
    const p0 = makePhotometricState({ exposure_fusion: false, exposure_fusion_sigma: 0.35 });
    const backend = makeBlockingBackend();
    const { view, applied } = renderSections("exposure_fusion", p0);

    const apply = view.getByRole("checkbox", { name: "Apply Exposure Fusion" }) as HTMLInputElement;
    fireEvent.click(apply);
    await waitFor(() => expect(backend.sent).toHaveLength(1));
    backend.flushNext();

    // The drag starts and ends only after the direct edit has been applied —
    // the commit must still merge onto the checkbox result.
    const slider = view.getByRole("slider", { name: "Sigma:" }) as HTMLInputElement;
    fireEvent.pointerDown(slider);
    fireEvent.change(slider, { target: { value: "0.8" } });
    fireEvent.pointerUp(slider);
    await waitFor(() => expect(backend.sent).toHaveLength(2));
    expect(backend.sent[1].exposure_fusion_sigma).toBe(0.8);
    expect(backend.sent[1].exposure_fusion).toBe(true);

    backend.flushNext();
    await waitFor(() => expect(applied).toHaveLength(2));
  });
});
