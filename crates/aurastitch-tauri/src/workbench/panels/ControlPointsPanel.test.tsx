import React from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../i18n";
import { AppStoreProvider, useAppStore } from "../../app/store";
import { DialogsOutlet, DialogsProvider } from "../../components/dialogs/useDialogs";
import type { CpListResponse, ProjectStateResponse } from "../../app/types";
import { ControlPointsPanel } from "./ControlPointsPanel";

vi.mock("../../runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
    appPreviewImage: vi.fn(async () => ({
      url: "data:image/png;base64,AAA",
      preview_width: 320,
      preview_height: 200,
    })),
    revokePreviewUrl: vi.fn(),
  };
});

import { appInvoke, appPreviewImage } from "../../runtime";

const mockedInvoke = vi.mocked(appInvoke);
const mockedPreview = vi.mocked(appPreviewImage);

function cpResponse(): CpListResponse {
  return {
    points: [
      {
        index: 0,
        image_i: 0,
        image_j: 1,
        point_i: [64, 40],
        point_j: [70, 42],
        enabled: true,
        weight: 3,
        kind: "normal",
        error_px: 1.2,
      },
      {
        index: 1,
        image_i: 0,
        image_j: 1,
        point_i: [200, 120],
        point_j: [200, 120],
        enabled: true,
        weight: 3,
        kind: "normal",
        error_px: 0,
      },
      {
        // A (2,0) CP: image 2 has no CP with the selected pair's images
        // (0,1 is selected), so image 2's row-A badge stays untinted.
        index: 2,
        image_i: 2,
        image_j: 0,
        point_i: [10, 10],
        point_j: [12, 14],
        enabled: true,
        weight: 3,
        kind: "normal",
        error_px: null,
      },
    ],
    solution_available: true,
  };
}

function makeState(): ProjectStateResponse {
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
      camera_solution: {
        version: 1,
        poses: {},
        inputs_hash: "h",
        mean_reprojection_error_px: 0.4,
        solver: "test",
      },
    } as ProjectStateResponse["project"],
  } as ProjectStateResponse;
}

function Harness({ state, children }: { state: ProjectStateResponse; children?: React.ReactNode }) {
  return (
    <I18nProvider>
      <AppStoreProvider>
        <DialogsProvider>
          <Panel state={state} />
          {children}
          <DialogsOutlet />
        </DialogsProvider>
      </AppStoreProvider>
    </I18nProvider>
  );
}

function Panel({ state }: { state: ProjectStateResponse }) {
  const setProjectState = useAppStore((store) => store.setProjectState);
  React.useEffect(() => setProjectState(state), [setProjectState, state]);
  return <ControlPointsPanel />;
}

/** Reads the store's status/error line (the panel's cleanup readout surface). */
function ErrorProbe({ onError }: { onError: (error: string | null) => void }) {
  const error = useAppStore((store) => store.error);
  React.useEffect(() => {
    onError(error);
  }, [onError, error]);
  return null;
}

afterEach(() => {
  mockedInvoke.mockReset();
  mockedPreview.mockClear();
});

describe("ControlPointsPanel", () => {
  it("renders dual thumbnail rows, the pair list and the tool row", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "cp_list" ? cpResponse() : null
    );
    render(<Harness state={makeState()} />);
    // cp-list mounts before the async cp_list response lands (empty state
    // first), so wait for the data-derived rows rather than the container —
    // asserting immediately raced the response under parallel scheduling.
    await waitFor(() => expect(screen.getByTestId("cp-row-0")).toBeTruthy());
    // Both selector rows carry one badge per image.
    expect(screen.getByTestId("cp-badge-a-0")).toBeTruthy();
    expect(screen.getByTestId("cp-badge-b-2")).toBeTruthy();
    // The current pair (0,1) lists two CPs derived from the response.
    expect(screen.getByTestId("cp-row-0")).toBeTruthy();
    expect(screen.getByTestId("cp-row-1")).toBeTruthy();
    expect(screen.queryByTestId("cp-row-2")).toBeNull();
    // Distances render from the response (one decimal).
    expect(screen.getByText("1.2")).toBeTruthy();
    // Add tool + line-CP posture.
    expect(screen.getByTestId("cp-tool-add").getAttribute("aria-pressed")).toBe("true");
    const straight = screen.getByRole("option", { name: "Straight" }) as HTMLOptionElement;
    expect(straight.disabled).toBe(true);
    expect((screen.getByTestId("cp-type-select") as HTMLSelectElement).value).toBe("normal");
  });

  it("tints pair badges when a pair has CPs (derived from the response)", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "cp_list" ? cpResponse() : null
    );
    render(<Harness state={makeState()} />);
    // The tint derives from the async cp_list response, which lands on a
    // second render after cp-list first mounts. Wait for the tinted state
    // itself (retry semantics, like the row waits above) — a bare
    // waitFor(cp-list) + immediate assert raced the response under parallel
    // scheduling and flaked.
    await waitFor(() =>
      expect(screen.getByTestId("cp-badge-a-0").className).toContain("pt-cp-badge-cp")
    );
    // Images 0 and 1 form the selected pair (CPs exist): their badges tint.
    // Image 2's row-A badge stays untinted; it is computed in the same render
    // pass from the same response, so it is stable once the tint has landed.
    expect(screen.getByTestId("cp-badge-a-2").className).not.toContain("pt-cp-badge-cp");
  });

  it("deletes a control point through cp_delete", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "cp_list" ? cpResponse() : makeState()
    );
    render(<Harness state={makeState()} />);
    await waitFor(() => expect(screen.getByTestId("cp-row-0")).toBeTruthy());
    fireEvent.click(screen.getByLabelText("Delete control point 1"));
    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "cp_delete");
      expect(call).toBeTruthy();
      expect(call![1]).toEqual({ cp_index: 0 });
    });
  });

  it("shows the em-dash posture when no solution is available", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) =>
      cmd === "cp_list"
        ? { points: [], solution_available: false }
        : null
    );
    render(<Harness state={makeState()} />);
    await waitFor(() => expect(screen.getByText("Distances: align first")).toBeTruthy());
  });

  it("cleanup non-adjacent: form dialog → cp_cleanup_non_adjacent → status readout", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "cp_list") return cpResponse();
      if (cmd === "cp_cleanup_non_adjacent") {
        return {
          removed: 1,
          before: 3,
          after: 2,
          auto_before: 12,
          auto_after: 10,
          state: makeState(),
        };
      }
      return null;
    });
    let lastError: string | null = null;
    render(
      <Harness state={makeState()}>
        <ErrorProbe
          onError={(error) => {
            lastError = error;
          }}
        />
      </Harness>
    );
    await waitFor(() => expect(screen.getByTestId("cp-row-0")).toBeTruthy());

    // The tools row hosts the cleanup action; it opens the limits dialog.
    fireEvent.click(screen.getByTestId("cp-tool-cleanup"));
    const indexField = await screen.findByLabelText("Max image index distance");
    screen.getByLabelText("Max match graph distance");

    // Both limits empty is a no-op — the dialog blocks the confirm until at
    // least one limit is set.
    const confirm = screen.getByRole("button", { name: "Cleanup" });
    expect((confirm as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(indexField, { target: { value: "2" } });
    fireEvent.click(confirm);

    await waitFor(() => {
      const call = mockedInvoke.mock.calls.find(([cmd]) => cmd === "cp_cleanup_non_adjacent");
      expect(call).toBeTruthy();
      expect(call![1]).toEqual({ max_index_distance: 2, max_graph_distance: null });
    });
    // The result readout lands on the status line; the session state from the
    // response is applied and the CP list refreshes.
    await waitFor(() =>
      expect(lastError).toBe("Cleanup removed 1 control points (3 → 2).")
    );
  });
});
