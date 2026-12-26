/**
 * ViewSection tests: the Detail Viewer "View" sidebar section —
 * numeric inputs dispatching view state, the pitch nudge buttons + ○ reset,
 * the focus-scoped arrow-key nudges (Shift = 10°), and the disabled
 * planar-output state with the 360° tooltip.
 */

import { fireEvent, render, screen } from "@testing-library/react";
import React from "react";
import { describe, expect, it, vi, type Mock } from "vite-plus/test";
import { I18nProvider } from "../../i18n";
import { DV_DEFAULT_VIEW, type DvViewState } from "./viewMath";
import { ViewSection } from "./ViewSection";

function renderSection(overrides?: {
  view?: DvViewState;
  spherical?: boolean;
  expanded?: boolean;
  onViewChange?: Mock;
}) {
  const onViewChange = overrides?.onViewChange ?? vi.fn();
  render(
    <I18nProvider>
      <ViewSection
        expanded={overrides?.expanded ?? true}
        onToggleExpanded={() => {}}
        view={overrides?.view ?? DV_DEFAULT_VIEW}
        onViewChange={onViewChange}
        spherical={overrides?.spherical ?? true}
      />
    </I18nProvider>,
  );
  return { onViewChange };
}

function lastCallArg(mock: Mock): DvViewState {
  const calls = mock.mock.calls;
  return calls[calls.length - 1][0] as DvViewState;
}

describe("ViewSection", () => {
  it("collapses and expands through the header (aria-expanded)", () => {
    let expanded = false;
    const onViewChange = vi.fn();
    const element = () => (
      <I18nProvider>
        <ViewSection
          expanded={expanded}
          onToggleExpanded={() => {
            expanded = !expanded;
            rerender(element());
          }}
          view={DV_DEFAULT_VIEW}
          onViewChange={onViewChange}
          spherical
        />
      </I18nProvider>
    );
    const { rerender } = render(element());

    let header = screen.getByTestId("dv-section-view-header");
    expect(header).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("dv-view-body")).toBeNull();
    fireEvent.click(header);
    header = screen.getByTestId("dv-section-view-header");
    expect(header).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByTestId("dv-view-body")).toBeTruthy();
    fireEvent.click(header);
    expect(screen.queryByTestId("dv-view-body")).toBeNull();
  });

  it("dispatches committed yaw/pitch/FoV edits (clamped) to view state", () => {
    const { onViewChange } = renderSection();
    const yaw = screen.getByRole("textbox", { name: "Yaw" });
    fireEvent.change(yaw, { target: { value: "42.5" } });
    fireEvent.blur(yaw);
    expect(lastCallArg(onViewChange)).toEqual({ yawDeg: 42.5, pitchDeg: 0, fovDeg: 50 });

    const fov = screen.getByRole("textbox", { name: "Field of view" });
    fireEvent.change(fov, { target: { value: "999" } });
    fireEvent.blur(fov);
    expect(lastCallArg(onViewChange)).toEqual({ yawDeg: 0, pitchDeg: 0, fovDeg: 150 });
  });

  it("nudges pitch with the ↓/↑ buttons (1°) around the current pitch", () => {
    const { onViewChange } = renderSection({ view: { yawDeg: 10, pitchDeg: -2, fovDeg: 60 } });
    fireEvent.click(screen.getByTitle("Nudge pitch down"));
    expect(lastCallArg(onViewChange)).toEqual({ yawDeg: 10, pitchDeg: -3, fovDeg: 60 });
    fireEvent.click(screen.getByTitle("Nudge pitch up"));
    expect(lastCallArg(onViewChange)).toEqual({ yawDeg: 10, pitchDeg: -1, fovDeg: 60 });
  });

  it("clamps the pitch nudges at the zenith/nadir", () => {
    const { onViewChange } = renderSection({ view: { yawDeg: 0, pitchDeg: 90, fovDeg: 50 } });
    fireEvent.click(screen.getByTitle("Nudge pitch up"));
    expect(lastCallArg(onViewChange).pitchDeg).toBe(90);
  });

  it("resets yaw 0 / pitch 0 / FoV 50° with the ○ button", () => {
    const { onViewChange } = renderSection({ view: { yawDeg: 37, pitchDeg: -12, fovDeg: 90 } });
    fireEvent.click(screen.getByTitle("Reset view"));
    expect(lastCallArg(onViewChange)).toEqual(DV_DEFAULT_VIEW);
  });

  it("nudges yaw/pitch 1° from the focused section body (Shift = 10°)", () => {
    const { onViewChange } = renderSection();
    const body = screen.getByTestId("dv-view-body");
    fireEvent.keyDown(body, { key: "ArrowLeft" });
    expect(lastCallArg(onViewChange).yawDeg).toBe(1);
    fireEvent.keyDown(body, { key: "ArrowRight", shiftKey: true });
    expect(lastCallArg(onViewChange).yawDeg).toBe(-10);
    fireEvent.keyDown(body, { key: "ArrowUp" });
    expect(lastCallArg(onViewChange).pitchDeg).toBe(1);
    fireEvent.keyDown(body, { key: "ArrowDown", shiftKey: true });
    expect(lastCallArg(onViewChange).pitchDeg).toBe(-10);
  });

  it("wraps yaw at the seam while nudging", () => {
    const { onViewChange } = renderSection({ view: { yawDeg: 180, pitchDeg: 0, fovDeg: 50 } });
    fireEvent.keyDown(screen.getByTestId("dv-view-body"), { key: "ArrowLeft" });
    expect(lastCallArg(onViewChange).yawDeg).toBe(-179);
  });

  it("keeps native arrow stepping in the numeric inputs (no double nudge)", () => {
    const { onViewChange } = renderSection();
    const yaw = screen.getByRole("textbox", { name: "Yaw" });
    // ArrowUp is the collision case: the PtNumberField's own stepper commits
    // its yaw step, and the section-body nudge (a pitch change) must not
    // double-fire — exactly one commit, and it is the field's own.
    fireEvent.keyDown(yaw, { key: "ArrowUp" });
    expect(onViewChange).toHaveBeenCalledTimes(1);
    expect(lastCallArg(onViewChange)).toEqual({ yawDeg: 1, pitchDeg: 0, fovDeg: 50 });
    // ArrowLeft never steps a PtNumberField, and the body guard skips it too.
    fireEvent.keyDown(yaw, { key: "ArrowLeft" });
    expect(onViewChange).toHaveBeenCalledTimes(1);
  });

  it("disables the controls for planar outputs with the 360° tooltip", () => {
    const { onViewChange } = renderSection({ spherical: false });
    expect(screen.getByRole("textbox", { name: "Yaw" })).toBeDisabled();
    expect(screen.getByRole("textbox", { name: "Pitch" })).toBeDisabled();
    expect(screen.getByRole("textbox", { name: "Field of view" })).toBeDisabled();
    // Disabled nudge buttons swap their functional titles for the tooltip.
    const down = screen.getByRole("button", { name: "↓" });
    expect(down).toBeDisabled();
    expect(down.getAttribute("title")).toBe("Available for 360° panoramas");
    expect(screen.getByRole("button", { name: "○" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "↑" })).toBeDisabled();
    expect(screen.getByText("Available for 360° panoramas")).toBeTruthy();
    // Keyboard nudges stay inert too.
    fireEvent.keyDown(screen.getByTestId("dv-view-body"), { key: "ArrowLeft" });
    expect(onViewChange).not.toHaveBeenCalled();
  });

  it("round-trips the reset through the parent state (fields return to 0/0/50)", () => {
    function Harness() {
      const [view, setView] = React.useState<DvViewState>({
        yawDeg: 37,
        pitchDeg: -12,
        fovDeg: 90,
      });
      return (
        <I18nProvider>
          <ViewSection
            expanded
            onToggleExpanded={() => {}}
            view={view}
            onViewChange={setView}
            spherical
          />
        </I18nProvider>
      );
    }
    render(<Harness />);
    fireEvent.click(screen.getByTitle("Reset view"));
    expect(screen.getByRole("textbox", { name: "Yaw" })).toHaveValue("0");
    expect(screen.getByRole("textbox", { name: "Pitch" })).toHaveValue("0");
    expect(screen.getByRole("textbox", { name: "Field of view" })).toHaveValue("50");
  });
});
