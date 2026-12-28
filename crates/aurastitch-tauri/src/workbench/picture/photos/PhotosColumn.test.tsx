import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider } from "../../../app/store";
import type { ProjectStateResponse } from "../../../app/types";
import { DialogsProvider } from "../../../components/dialogs/useDialogs";
import { I18nProvider } from "../../../i18n";
import { makeState } from "../../../test/appTestHarness";
import { rotationMatrixFromYawPitchRollDeg } from "../../math/euler";
import { usePictureState } from "../pictureState";
import { usePointsState } from "../points/pointsState";
import { AllPhotos } from "./AllPhotos";
import { PhotosColumn } from "./PhotosColumn";
import { PhotoTools } from "./PhotoTools";

vi.mock("../../../runtime", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../runtime")>()),
  appInvoke: vi.fn(async (command: string) =>
    command === "cp_list"
      ? {
          solution_available: true,
          points: [1, 2, 3].map((index) => ({
            index,
            image_i: 0,
            image_j: 1,
            enabled: true,
            error_px: index,
          })),
        }
      : { width: 6000, height: 4000 },
  ),
  appPreviewImage: vi.fn(async () => ({ url: "data:image/png;base64,AAA" })),
}));

const run = vi.fn(async () => null);
const batch = vi.fn(async () => true);
const commits = { run, batch } as never;
const actions = {
  images_remove_selected: vi.fn(),
  images_move_selected: vi.fn(),
  images_sort: vi.fn(),
  images_open_containing_folder: vi.fn(),
};
const onSelect = vi.fn();
const onBeforeInclude = vi.fn();
const onAlign = vi.fn();

function project(change?: (state: ProjectStateResponse) => void): ProjectStateResponse {
  const state = makeState([{ path: "/p/a.jpg" }, { path: "/p/b.jpg" }, { path: "/p/c.jpg" }]);
  state.project.camera_solution = {
    poses: Object.fromEntries(
      [0, 1, 2].map((id) => [
        String(id),
        { rotation: rotationMatrixFromYawPitchRollDeg(id * 10, 1, 2) },
      ]),
    ),
  } as never;
  state.project.photometric = { ...state.project.photometric, wb_kelvin: 0, wb_tint: 0 };
  change?.(state);
  return state;
}

function show(state: ProjectStateResponse, ids: number[], table = false) {
  const shared = {
    projectState: state,
    selected: new Set(ids),
    commits,
    onSelect,
    onBeforeInclude,
  };
  return render(
    <I18nProvider>
      <AppStoreProvider>
        <DialogsProvider>
          {table ? (
            <>
              <AllPhotos {...shared} onClose={vi.fn()} />
              <PhotoTools {...shared} commandActions={actions as never} onAlign={onAlign} />
            </>
          ) : (
            <PhotosColumn {...shared} engine={null} onOpenGroup={vi.fn()} />
          )}
        </DialogsProvider>
      </AppStoreProvider>
    </I18nProvider>,
  );
}
const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  vi.clearAllMocks();
  usePointsState.setState({ pair: null });
  usePictureState.setState({ mode: "photos", allPhotos: false });
});

describe("column of Photos", () => {
  it("lists all photos with their links and uses or leaves them out", async () => {
    show(project(), []);
    expect(await screen.findByRole("button", { name: /Photo 1\s*1 link/ })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("checkbox", { name: "Use photo 2" }));
    expect(onBeforeInclude).toHaveBeenCalled();
    expect(run).toHaveBeenCalledWith("project_set_images_enabled", {
      image_ids: [1],
      enabled: false,
    });
    fireEvent.click(screen.getByRole("button", { name: /Photo 3/ }));
    expect(onSelect).toHaveBeenCalledWith([2]);
  });

  it("opens the points of a pair", async () => {
    show(project(), [1]);
    fireEvent.click(await screen.findByRole("button", { name: /Photo 1\s*3 points, 2\.0 px/ }));
    expect(usePictureState.getState().mode).toBe("points");
    expect(usePointsState.getState().pair).toEqual([0, 1]);
  });

  it("stores exposure and warmth of several photos in one step", () => {
    show(
      project((state) => {
        state.project.images[0].exposure_gain_rgb = [2, 2, 2];
      }),
      [0, 1],
    );
    const exposure = screen.getByRole("textbox", { name: "Exposure" });
    expect(exposure).toHaveValue("0.5 EV");
    fireEvent.change(exposure, { target: { value: "1" } });
    fireEvent.blur(exposure);
    expect(batch).toHaveBeenCalledWith([
      ["project_set_image_photometric", { image_ids: [0], exposure_offset_stops: 1.5 }],
      ["project_set_image_photometric", { image_ids: [1], exposure_offset_stops: 0.5 }],
    ]);
  });

  it("goes back to the automatic light", () => {
    show(
      project((state) => {
        state.project.images[0].exposure_gain_rgb = [2, 2, 2];
      }),
      [0],
    );
    press("Back to automatic");
    expect(run).toHaveBeenCalledWith("project_set_image_photometric", {
      image_ids: [0],
      exposure_automatic: true,
      kelvin_offset: 0,
      tint_offset: 0,
    });
  });

  it("keeps a photo fixed, and says what that means for the others", () => {
    const { unmount } = show(project(), [1]);
    fireEvent.click(screen.getByRole("checkbox", { name: "Keep this photo fixed" }));
    expect(run).toHaveBeenCalledWith("project_set_optimize", {
      settings: expect.objectContaining({ fixed_images: [1] }),
    });
    unmount();
    show(
      project((state) => {
        state.project.optimize = { fixed_images: [0] } as never;
      }),
      [1],
    );
    expect(screen.getByText(/While another photo is kept fixed/)).toBeInTheDocument();
  });
});

describe("table of all photos", () => {
  it("stores a typed number with Enter and takes it back with Escape", () => {
    show(project(), [], true);
    const turn = screen.getByRole("textbox", { name: "Turn, Photo 2" });
    expect(turn).toHaveValue("10");
    fireEvent.change(turn, { target: { value: "12,5" } });
    fireEvent.keyDown(turn, { key: "Enter" });
    expect(batch).toHaveBeenCalledWith([
      ["project_set_image_pose", { image_id: 1, yaw_deg: 12.5 }],
    ]);
    fireEvent.change(turn, { target: { value: "99" } });
    fireEvent.keyDown(turn, { key: "Escape" });
    expect(turn).toHaveValue("10");
    fireEvent.keyDown(turn, { key: "ArrowDown" });
    expect(screen.getByRole("textbox", { name: "Turn, Photo 3" })).toHaveFocus();
  });

  it("filters, sorts and selects a range", async () => {
    show(project(), [], true);
    fireEvent.click(screen.getByRole("button", { name: "Name" }));
    fireEvent.click(screen.getByRole("button", { name: "Name" }));
    const names = () => screen.getAllByRole("rowheader").map((cell) => cell.textContent);
    expect(names()).toEqual(["c.jpg", "b.jpg", "a.jpg"]);
    fireEvent.click(screen.getByText("c.jpg"));
    fireEvent.click(screen.getByText("a.jpg"), { shiftKey: true });
    expect(onSelect).toHaveBeenLastCalledWith([2, 1, 0]);
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "b.jpg" } });
    await waitFor(() => expect(names()).toEqual(["b.jpg"]));
    expect(screen.getByText("1 of 3")).toBeInTheDocument();
  });

  it("does everything the old panel did with the selected photos", async () => {
    show(
      project((state) => {
        state.project.metadata_placement = {
          ...state.project.metadata_placement!,
          enabled: true,
        };
      }),
      [0, 1],
      true,
    );
    press("Leave out");
    press("Remove");
    press("By name");
    press("Find brackets");
    press("Look up again");
    press("Line up again");
    fireEvent.click(screen.getAllByRole("button", { name: "Same for all" })[0]);
    fireEvent.click(screen.getByRole("checkbox", { name: "Start from the camera's directions" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Also for the selected photos" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Taken from another spot" }));
    fireEvent.click(screen.getByRole("radio", { name: "Always" }));
    const image_ids = [0, 1];
    expect(run.mock.calls).toEqual([
      ["project_set_images_enabled", { image_ids, enabled: false }],
      ["project_auto_detect_brackets", undefined],
      ["project_reapply_camera_metadata", { image_ids }],
      ["project_set_image_groups", { image_ids, exposure_group: "group 1", wb_group: null }],
      ["project_set_metadata_placement_project_enabled", { enabled: false }],
      ["project_set_metadata_placement_image_enabled", { image_ids, enabled: false }],
      ["project_set_images_viewpoint_correction", { image_ids, enabled: true }],
      ["project_set_metadata_placement_already_positioned_mode", { mode: "on" }],
    ]);
    expect(actions.images_remove_selected).toHaveBeenCalled();
    expect(actions.images_sort).toHaveBeenCalled();
    expect(onAlign).toHaveBeenCalled();
  });

  it("changes the camera data of the selected photos", async () => {
    show(project(), [0, 2], true);
    fireEvent.click(screen.getAllByRole("button", { name: "Change\u2026" })[0]);
    const dialog = await screen.findByRole("dialog");
    fireEvent.change(within(dialog).getAllByRole("textbox")[0], { target: { value: "Nikon" } });
    fireEvent.click(within(dialog).getByRole("button", { name: /Apply|Save|OK/ }));
    await waitFor(() =>
      expect(run).toHaveBeenCalledWith("project_set_image_camera_override", {
        image_ids: [0, 2],
        override_value: expect.objectContaining({ camera_make: "Nikon" }),
      }),
    );
  });
});
