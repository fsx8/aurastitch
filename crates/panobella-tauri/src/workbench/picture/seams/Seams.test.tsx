/** The Seams mode without a graphics card: clicks, painted lines, the guard
 * and what is sent to the backend. */

import { makeState } from "../../../test/appTestHarness";

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { I18nProvider } from "../../../i18n";
import type { SeamStroke } from "../../panoramaEditor/seam/seamTool";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import type { PeEngine } from "../../renderer/PeEngine";
import { StageIdle } from "../stage/StageIdle";
import { SeamLayer } from "./SeamLayer";
import { SeamsColumn } from "./SeamsColumn";
import { useSeamState } from "./seamState";
import { sceneOfRow } from "./testScene";

const candidates = vi.hoisted(() => vi.fn());
vi.mock("../../../runtime", async (original) => ({
  ...(await original<Record<string, unknown>>()),
  appPreviewImages: candidates,
}));

function projectWith(photometric: Record<string, unknown>): ProjectStateResponse {
  const state: ProjectStateResponse = makeState([
    { path: "/a.jpg", enabled: true },
    { path: "/b.jpg", enabled: true },
  ]);
  const { project } = state;
  project.images = project.images.map((image, id) => ({ ...image, id }));
  project.photometric = { ...project.photometric, ...photometric };
  project.editor = { ...project.editor, output_width: 12000, output_height: 6000, crop_rect: null };
  return state;
}

function engineOf(yaws: number[]): PeEngine {
  const canvas = document.createElement("canvas");
  Object.defineProperty(canvas, "clientWidth", { value: 1200 });
  Object.defineProperty(canvas, "clientHeight", { value: 600 });
  return {
    canvasElement: canvas,
    renderer: null,
    scene: sceneOfRow(yaws),
    panHeld: false,
    cropOrCanvas: { x: 0, y: 0, width: 12000, height: 6000 },
    baseCanvasAffine: () => [0.1, 0, 0, 0.1, 0, 0],
    canvasPxToBasePx: (x: number, y: number) => [x * 10 - 0.5, y * 10 - 0.5],
  } as unknown as PeEngine;
}

function show(photometric: Record<string, unknown> = { seam: "on", seam_mode: "graphcut" }) {
  const strokes: SeamStroke[] = [];
  const run = vi.fn<EditorCommits["run"]>(async () => null);
  const commits = {
    run,
    seamStroke: async (stroke: SeamStroke) => {
      strokes.push(stroke);
      return true;
    },
  } as unknown as EditorCommits;
  const projectState = projectWith(photometric);
  const engine = engineOf([-10, 10]);
  render(
    <I18nProvider>
      <AppStoreProvider>
        <SeamLayer
          projectState={projectState}
          engine={engine}
          idle={new StageIdle()}
          commits={commits}
        />
        <SeamsColumn projectState={projectState} commits={commits} disabled={false} />
      </AppStoreProvider>
    </I18nProvider>,
  );
  const layer = screen.getByTestId("seam-layer");
  const pointer = (type: "Down" | "Move" | "Up", clientX: number, clientY: number) =>
    fireEvent[`pointer${type}`](layer, { button: 0, pointerId: 1, clientX, clientY });
  return { strokes, run, engine, pointer, layer };
}

beforeEach(() => {
  candidates.mockReset();
  candidates.mockResolvedValue({ urls: [], image_ids: [] });
});
afterEach(() => act(() => useSeamState.setState({ spot: null, size: null, liveSize: null })));

describe("the Seams mode", () => {
  it("shows the photos of a clicked spot and uses the chosen one there", async () => {
    const { strokes, pointer } = show();
    pointer("Down", 600, 300);
    pointer("Move", 601, 301);
    pointer("Up", 601, 301);
    const dialog = screen.getByRole("dialog", { name: "Take this spot from" });
    expect(dialog).toBeTruthy();
    // Asked for in the background; the photos can be chosen before.
    fireEvent.click(screen.getByRole("button", { name: "Photo 2" }));
    expect(strokes).toHaveLength(1);
    expect(strokes[0]).toMatchObject({ imageId: 1, erase: false });
    expect(strokes[0].dabs).toEqual([{ x: 5999.5, y: 2999.5 }]);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(
      screen.getByRole("button", { name: "Spot in the panorama" }),
    );
    expect(await screen.findByText("Photo 2 is used here now.")).toBeTruthy();
  });

  it("sends a painted line as one stroke", () => {
    const { strokes, pointer } = show();
    pointer("Down", 500, 300);
    for (let x = 510; x <= 700; x += 10) pointer("Move", x, 300);
    pointer("Up", 700, 300);
    expect(strokes).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "Photo 1" }));
    expect(strokes).toHaveLength(1);
    const { dabs } = strokes[0];
    expect(dabs[0].x).toBeCloseTo(4999.5);
    expect(dabs[dabs.length - 1].x).toBeCloseTo(6999.5);
  });

  it("does the same with the keyboard alone", () => {
    const { strokes } = show();
    const spot = screen.getByRole("button", { name: "Spot in the panorama" });
    act(() => spot.focus());
    for (let i = 0; i < 5; i += 1) fireEvent.keyDown(spot, { key: "ArrowRight" });
    fireEvent.keyDown(spot, { key: "Enter" });
    const [first, second] = ["Photo 1", "Photo 2"].map((name) =>
      screen.getByRole("button", { name }),
    );
    expect([first, second]).toContain(document.activeElement);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    fireEvent.click(document.activeElement!);
    expect(strokes).toHaveLength(1);
    expect(strokes[0].dabs[0].x).toBeCloseTo((600 + 5 * 12) * 10 - 0.5);
    expect(document.activeElement).toBe(spot);
  });

  it("asks the backend for the pictures that it cannot draw", async () => {
    const { pointer } = show();
    pointer("Down", 600, 300);
    pointer("Up", 600, 300);
    await waitFor(() => expect(candidates).toHaveBeenCalledTimes(1));
    const [command, args] = candidates.mock.calls[0];
    expect(command).toBe("seam_spot_candidates");
    expect(args).toMatchObject({ x: 5999.5, y: 2999.5, radius: 480 });
  });

  it("leaves the pointer to the picture while Space moves it", () => {
    const { engine, pointer } = show();
    (engine as { panHeld: boolean }).panHeld = true;
    pointer("Down", 600, 300);
    pointer("Up", 600, 300);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each([
    ["off", "graphcut", "Turn on seams"],
    ["on", "simple", "Use the best seams"],
  ])("offers one button while a choice has no effect (%s, %s)", (seam, seam_mode, name) => {
    const { run, pointer } = show({ seam, seam_mode });
    pointer("Down", 600, 300);
    pointer("Up", 600, 300);
    const dialog = screen.getByRole("dialog");
    expect(dialog.querySelector(".pw-choices")).toBeNull();
    const [button] = screen.getAllByRole("button", { name });
    fireEvent.click(button);
    expect(run).toHaveBeenCalledWith("project_set_photometric", {
      settings: expect.objectContaining({ seam: "on", seam_mode: "graphcut" }),
    });
    expect(candidates).not.toHaveBeenCalled();
  });
});
