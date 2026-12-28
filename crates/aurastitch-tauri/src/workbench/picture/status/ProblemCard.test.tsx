import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { BACKEND_TEXTS } from "../../../app/jobTexts";
import type { ProjectStateResponse } from "../../../app/types";
import type { UnplacedReason } from "../../../app/types/project";
import { I18nProvider } from "../../../i18n";
import { makeState } from "../../../test/appTestHarness";
import { usePictureState } from "../pictureState";
import { usePointsState } from "../points/pointsState";
import { alignmentStatus } from "./alignmentStatus";
import { searchCloser, useCloserSearch } from "./closerSearch";
import { ProblemCard } from "./ProblemCard";

vi.mock("../../../runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../runtime")>()),
  appInvoke: vi.fn(),
}));
import { appInvoke } from "../../../runtime";
const invoke = vi.mocked(appInvoke);

type Photo = ProjectStateResponse["project"]["images"][number];

const paths = ["/a.jpg", "/b.jpg", "/c.jpg", "/d.jpg"];

function show(reasons: Record<number, UnplacedReason>, failure: string | null = null) {
  const state = makeState(paths.map((path) => ({ path })));
  for (const image of state.project.images) {
    const reason = reasons[image.id];
    if (reason) Object.assign(image, { enabled: false, unplaced: reason });
  }
  const placed =
    failure === null ? state.project.images.filter((image: Photo) => image.enabled) : [];
  state.project.camera_solution = {
    poses: Object.fromEntries(placed.map((image: Photo) => [String(image.id), {}])),
    mean_reprojection_error_px: 1,
  } as never;
  state.project.control_points = { version: 1, points: [] };
  const calls = {
    onSelect: vi.fn(),
    onAlign: vi.fn(),
    onSearch: vi.fn(),
    onLeaveOut: vi.fn(),
  };
  const card = () => (
    <I18nProvider>
      <ProblemCard
        project={state.project}
        status={alignmentStatus(state)}
        failure={failure}
        selected={new Set()}
        {...calls}
      />
    </I18nProvider>
  );
  const view = render(card());
  return { ...calls, project: state.project, again: () => view.rerender(card()) };
}
const press = (name: string | RegExp) => fireEvent.click(screen.getByRole("button", { name }));

afterEach(() => {
  invoke.mockReset();
  useCloserSearch.setState({ path: null, jobId: null, outcomes: {} });
  usePictureState.setState({ mode: "frame" });
  usePointsState.setState({ pair: null });
});

describe("card for photos that do not connect", () => {
  it.each([
    ["few_points", /Too little in it matched/],
    ["no_overlap", /Nothing in it was found in another photo/],
    ["blurred", /too blurred/],
  ] as const)("says why: %s", (reason, text) => {
    show({ 2: reason });
    expect(screen.getByRole("region", { name: "Photo 3 does not connect" })).toHaveTextContent(
      text,
    );
    expect(screen.getByText(/The other 3 photos are joined/)).toBeInTheDocument();
  });

  it("offers three ways out", () => {
    const { onSearch, onLeaveOut } = show({ 2: "few_points" });
    press("Search photo 3 more closely");
    expect(onSearch).toHaveBeenCalledWith(2);
    press("Leave photo 3 out");
    expect(onLeaveOut).toHaveBeenCalledWith([2]);
    press("Set matching points by hand");
    expect(usePictureState.getState().mode).toBe("points");
    expect(usePointsState.getState().pair).toEqual([1, 2]);
  });

  it("goes through several photos", () => {
    const { onSelect, onLeaveOut } = show({ 1: "blurred", 3: "few_points" });
    press("Photo 4");
    expect(onSelect).toHaveBeenCalledWith([3]);
    press("Leave all 2 out");
    expect(onLeaveOut).toHaveBeenCalledWith([1, 3]);
  });

  it("lines up with points set by hand", () => {
    const { project, again, onAlign } = show({ 2: "few_points" });
    project.control_points = {
      version: 1,
      points: [
        { id: "mine", image_i: 2, image_j: 1, point_i: [1, 1], point_j: [1, 1] },
        { id: "auto_1", image_i: 2, image_j: 0, point_i: [1, 1], point_j: [1, 1] },
      ],
    };
    again();
    press("Line up with these points");
    expect(onAlign).toHaveBeenCalled();
  });

  it("gives the reason of a failed alignment, without its code", () => {
    const { onAlign } = show({}, `AS-ALIGN-7: ${BACKEND_TEXTS[0]}`);
    expect(screen.getByText(BACKEND_TEXTS[0])).toBeInTheDocument();
    press("Try again");
    expect(onAlign).toHaveBeenCalled();
  });

  it("stays away when all photos connect", () => {
    show({});
    expect(screen.queryByRole("region")).toBeNull();
  });
});

describe("closer search", () => {
  const start = (project: { images: Array<{ id: number; image: { path: string } }> }) => {
    const calls = { onStart: vi.fn(), onNothing: vi.fn(), onConnected: vi.fn(async () => {}) };
    const done = searchCloser({ photo: project.images[2], photos: project.images, ...calls });
    return { ...calls, done };
  };
  const answer = (job: object, result: object = {}) =>
    invoke.mockImplementation(async (command) =>
      command === "job_get" ? { job, logs: [], result_json: JSON.stringify(result) } : "job-1",
    );

  it("says what it found and suggests points when that is too little", async () => {
    answer({ status: "succeeded" }, { connected: false, points: 5, best_pair: 3 });
    const { project } = show({ 2: "few_points" });
    const search = start(project);
    expect(await search.done).toBe(false);
    expect(search.onNothing).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(/found only 5 matches, with photo 4/)).toBeInTheDocument();
    press("Set matching points by hand");
    expect(usePointsState.getState().pair).toEqual([2, 3]);
  });

  it("reads the project when the photo connected", async () => {
    answer({ status: "succeeded" }, { connected: true, points: 40, best_pair: 1 });
    const search = start(show({ 2: "few_points" }).project);
    expect(await search.done).toBe(true);
    expect(search.onConnected).toHaveBeenCalled();
    expect(search.onNothing).not.toHaveBeenCalled();
  });

  it("can be stopped, and shows an error", async () => {
    answer({ status: "running" });
    const { project } = show({ 2: "few_points" });
    const search = start(project);
    await waitFor(() => expect(useCloserSearch.getState().jobId).toBe("job-1"));
    press("Searching\u2026");
    expect(invoke).toHaveBeenCalledWith("job_cancel", { job_id: "job-1" });
    answer({ status: "failed", message: "AS-X: Align the photos first." });
    expect(await search.done).toBe(false);
    expect(await screen.findByText(/Align the photos first\./)).toBeInTheDocument();
  });
});
