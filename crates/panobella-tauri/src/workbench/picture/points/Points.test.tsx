/** The Points mode without a graphics card: what the column and the table say
 * and which commands they send. */

import { makeState } from "../../../test/appTestHarness";

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { insideUndoGroup } from "../../../app/undoGroups";
import { DialogsProvider } from "../../../components/dialogs/useDialogs";
import { I18nProvider } from "../../../i18n";
import type { EditorCommits } from "../../panoramaEditor/useEditorCommits";
import { placeForTab } from "../registry";
import { alignmentStatus } from "../status/alignmentStatus";
import { AllPoints } from "./AllPoints";
import { listPoints } from "./pointList";
import { PointsColumn } from "./PointsColumn";
import { likelyPartner, showPair, usePointsState } from "./pointsState";
import { usePointActions } from "./usePointActions";

type Given = Array<[i: number, j: number, error: number]>;
const USUAL: Given = [
  ...Array.from({ length: 12 }, (): Given[number] => [0, 1, 1]),
  [0, 1, 20],
  [0, 1, 12],
  ...Array.from({ length: 5 }, (): Given[number] => [1, 2, 2]),
  [1, 2, 30],
];

function projectWith(given: Given): { state: ProjectStateResponse; errors: Map<string, number> } {
  const state: ProjectStateResponse = makeState([
    { path: "/a.jpg", enabled: true },
    { path: "/b.jpg", enabled: true },
    { path: "/c.jpg", enabled: true },
  ]);
  const { project } = state;
  project.images = project.images.map((image, id) => ({ ...image, id }));
  const errors = new Map<string, number>();
  project.control_points = {
    version: 1,
    points: given.map(([image_i, image_j, error], n) => {
      errors.set(`${image_i}:${n},1:${image_j}:${n},2`, error);
      return { image_i, image_j, point_i: [n, 1], point_j: [n, 2], enabled: true };
    }),
  } as unknown as typeof project.control_points;
  return { state, errors };
}

function show(given: Given = USUAL, part: "column" | "table" = "column") {
  const { state, errors } = projectWith(given);
  const run = vi.fn<EditorCommits["run"]>(async () => state);
  const batch = vi.fn<EditorCommits["batch"]>(async () => state);
  const align = vi.fn(async () => true);
  const commits = { run, batch } as unknown as EditorCommits;
  const list = listPoints(state.project, errors);
  function Part() {
    const actions = usePointActions(commits, align);
    const pair = usePointsState((points) => points.pair);
    return part === "table" ? (
      <AllPoints projectState={state} list={list} actions={actions} />
    ) : (
      <PointsColumn
        projectState={state}
        status={alignmentStatus(state)}
        list={list}
        actions={actions}
        pair={pair}
        selected={new Set()}
      />
    );
  }
  render(
    <I18nProvider>
      <DialogsProvider>
        <AppStoreProvider>
          <Part />
        </AppStoreProvider>
      </DialogsProvider>
    </I18nProvider>,
  );
  return { run, batch, align, state, list };
}

afterEach(() =>
  act(() => usePointsState.setState({ pair: null, point: null, half: false, table: false })),
);

describe("the column of the Points mode", () => {
  it("says how many points are too far off before it removes them", async () => {
    const { run, align } = show();
    expect(screen.getByText("3 of 20 points are more than 5 px off.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Remove 3 and align again" }));
    await waitFor(() => expect(align).toHaveBeenCalledTimes(1));
    expect(run).toHaveBeenCalledWith("cp_delete_many", { indices: [19, 12, 13] });
  });

  it("does not line up the photos when nothing could be removed", async () => {
    const { run, align } = show();
    run.mockResolvedValue(null);
    fireEvent.click(screen.getByRole("button", { name: "Remove 3 and align again" }));
    await act(async () => {});
    expect(align).not.toHaveBeenCalled();
    expect(insideUndoGroup({ undo_len: 1, redo_len: 0 })).toBe(false);
  });

  it("lists the pairs worst first and opens one", () => {
    show();
    const pairs = within(screen.getByRole("list", { name: "Connected photos" }));
    const names = pairs.getAllByRole("button").map((button) => button.textContent);
    expect(names).toEqual(["2 \u2013 36 points6.7 px", "1 \u2013 214 points3.1 px"]);
    fireEvent.click(pairs.getAllByRole("button")[1]);
    expect(screen.getByRole("heading", { name: "Photos 1 and 2" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Remove 2 and align again" })).toBeInTheDocument();
  });

  it("removes one point of a pair with its button or the Delete key", async () => {
    const { run } = show();
    act(() => usePointsState.getState().openPair(0, 1));
    fireEvent.click(screen.getByRole("button", { name: "Remove point 14" }));
    expect(run).toHaveBeenLastCalledWith("cp_delete_many", { indices: [13] });
    const [first] = within(screen.getByRole("list", { name: /^Points/ })).getAllByRole("button");
    expect(first).toHaveTextContent("1320.0 px");
    fireEvent.keyDown(first, { key: "Delete" });
    expect(run).toHaveBeenLastCalledWith("cp_delete_many", { indices: [12] });
    await act(async () => {});
  });

  it("goes through the points of a pair with the arrow keys", () => {
    show();
    act(() => usePointsState.getState().openPair(0, 1));
    const list = within(screen.getByRole("list", { name: /^Points/ }));
    fireEvent.keyDown(list.getAllByRole("button")[0], { key: "ArrowDown" });
    const now = list.getByText("14").closest("button");
    expect(now).toHaveFocus();
    expect(now).toHaveAttribute("aria-current", "true");
    expect(usePointsState.getState().shown?.key).toBe(usePointsState.getState().point);
  });

  it("looks for more points in the open pair only", async () => {
    const { run } = show();
    act(() => usePointsState.getState().openPair(0, 1));
    fireEvent.click(screen.getByRole("button", { name: "Find more points" }));
    expect(run).toHaveBeenCalledWith("cp_assistant_regenerate", { pairs: [{ i: 0, j: 1 }] });
    expect(await screen.findByText("20 new points")).toBeInTheDocument();
  });

  it("does without points", () => {
    show([]);
    expect(screen.getByText(/^There are no matching points yet/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^All points/ })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Look at two photos" }));
    expect(usePointsState.getState().pair).toEqual([0, 1]);
  });
});

describe("the table of all points", () => {
  it("sorts, keeps those that are too far off, and removes the marked ones", async () => {
    const { run } = show(USUAL, "table");
    const grid = screen.getByRole("grid", { name: "All points" });
    expect(grid).toHaveAttribute("aria-rowcount", "21");
    fireEvent.click(screen.getByRole("radio", { name: "Too far off" }));
    expect(within(grid).getAllByRole("row")).toHaveLength(4);
    fireEvent.click(screen.getByRole("button", { name: /^Off by/ }));
    expect(within(grid).getAllByRole("row")[1]).toHaveTextContent("12.0 px");
    fireEvent.keyDown(grid, { key: "a", metaKey: true });
    fireEvent.keyDown(grid, { key: "Delete" });
    expect(run).toHaveBeenCalledWith("cp_delete_many", { indices: [13, 12, 19] });
    await act(async () => {});
  });

  it("opens a point in its two photos", () => {
    const { list } = show(USUAL, "table");
    fireEvent.keyDown(screen.getByRole("grid"), { key: "Enter" });
    expect(usePointsState.getState()).toMatchObject({ pair: [1, 2], point: list.points[19].key });
  });
});

it("puts a photo beside the one it shares most points with", () => {
  const { state } = projectWith([
    [0, 2, 1],
    [1, 2, 1],
    [2, 1, 1],
  ]);
  expect(likelyPartner(state.project, 2)).toBe(1);
  expect(likelyPartner({ ...state.project, control_points: null }, 0)).toBe(1);
  showPair(2, 1);
  expect(usePointsState.getState().pair).toEqual([1, 2]);
});

it("Escape closes the innermost thing first", () => {
  usePointsState.setState({ table: true });
  usePointsState.getState().openPair(0, 1, "p");
  usePointsState.getState().set({ half: true });
  const { close } = usePointsState.getState();
  expect([close(), close(), close(), close(), close()]).toEqual([true, true, true, true, false]);
});

it("commands that open the old panel come to this mode", () => {
  expect(placeForTab("control_points")).toEqual({ kind: "mode", id: "points" });
});
