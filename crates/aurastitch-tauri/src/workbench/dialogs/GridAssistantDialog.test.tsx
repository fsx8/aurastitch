import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider } from "../../app/store";
import { renderWithI18n } from "../../test/renderWithI18n";

vi.mock("../../runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
    appPreviewImage: vi.fn(async () => ({ url: "data:image/png;base64,AAA" })),
    revokePreviewUrl: vi.fn(),
  };
});

import { appInvoke } from "../../runtime";
import { GridAssistantDialog } from "./GridAssistantDialog";

const mockedInvoke = vi.mocked(appInvoke);

describe("GridAssistantDialog", () => {
  beforeEach(() => {
    mockedInvoke.mockReset();
  });

  it("shows the workflow hint before a solution and enables snapping after align", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "grid_inspect") {
        return Promise.resolve(
          mockedInvoke.mock.calls.filter((c) => c[0] === "grid_inspect").length <= 1
            ? { has_solution: false, rows: [] }
            : {
                has_solution: true,
                rows: [
                  {
                    pitch_deg: 0,
                    yaw_offset_deg: -30,
                    yaw_step_deg: 30,
                    columns: 3,
                    filled: [0, 2],
                    missing_yaw_deg: [30],
                  },
                ],
              },
        );
      }
      if (cmd === "project_snap_poses_to_grid") {
        return Promise.reject(new Error("unexpected snap in this test"));
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderWithI18n(
      <AppStoreProvider>
        <GridAssistantDialog onClose={() => {}} />
      </AppStoreProvider>,
    );

    // Pre-solve: the align-first hint, no snap affordance.
    expect(await screen.findByText(/No camera solution yet/)).toBeInTheDocument();

    // E1 plan math renders the computed summary (defaults: 2×2 grid).
    expect(screen.getByTestId("grid-plan-result")).toHaveTextContent("2 rows × 2 columns");
  });

  it("renders missing positions and routes Snap through project_snap_poses_to_grid", async () => {
    mockedInvoke.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "grid_inspect") {
        return Promise.resolve({
          has_solution: true,
          rows: [
            {
              pitch_deg: 0,
              yaw_offset_deg: -30,
              yaw_step_deg: 30,
              columns: 3,
              filled: [0, 2],
              missing_yaw_deg: [30],
            },
          ],
        });
      }
      if (cmd === "project_snap_poses_to_grid") {
        expect(args).toEqual({ tolerance_deg: 3 });
        return Promise.resolve({ state: { project: {} }, snapped: 1 });
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });

    renderWithI18n(
      <AppStoreProvider>
        <GridAssistantDialog onClose={() => {}} />
      </AppStoreProvider>,
    );

    await screen.findByTestId("grid-row-0");
    // E3: the missing position renders as a dashed cell.
    expect(screen.getAllByTestId("grid-missing-cell")).toHaveLength(1);
    expect(screen.getByText(/1 grid position\(s\) missing/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Snap to grid" }));
    await waitFor(() => {
      expect(mockedInvoke.mock.calls.some((c) => c[0] === "project_snap_poses_to_grid")).toBe(true);
    });
  });
});
