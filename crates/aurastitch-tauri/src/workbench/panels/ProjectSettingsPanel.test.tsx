import { fireEvent, render, screen, waitFor } from "@testing-library/react";
/**
 * ProjectSettingsPanel wiring tests.
 *
 * Covers the ADR-0017 auto-level opt-out (metadata_placement.auto_level) and
 * the IPC arg contract of the panel's own edit paths: every setter receives
 * its payload under the canonical `settings` key the backend commands
 * declare (a past regression shipped `optimize:`/`photometric:` keys that
 * the real backend rejects with "missing required key settings").
 */
import React from "react";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { AppStoreProvider, useAppStore } from "../../app/store";
import type { ProjectStateResponse } from "../../app/types";
import { DialogsProvider } from "../../components/dialogs/useDialogs";
import { I18nProvider } from "../../i18n";
import { ProjectSettingsPanel } from "./ProjectSettingsPanel";

// The panel imports appInvoke from "../../runtime" (src/runtime/index.ts);
// src/app/runtime re-exports it as a separate module id, so mock both.
vi.mock("../../runtime", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../runtime")>();
  return {
    ...actual,
    appInvoke: vi.fn(),
  };
});

import { appInvoke } from "../../runtime";

const mockedInvoke = vi.mocked(appInvoke);

afterEach(() => {
  mockedInvoke.mockReset();
});

function projectStateFixture(metadataPlacement: Record<string, unknown> = {}) {
  return {
    project_path: "/tmp/settings-demo.aurastitch.json",
    dirty: false,
    project: {
      version: 1,
      stitch_mode: "panorama",
      images: [] as unknown[],
      lens_groups: [],
      optimize: null,
      rig: null,
      stereo: null,
      straighten_constraints: null,
      photometric: {
        exposure_comp: "on",
        exposure_mode: "scalar",
        seam: "off",
        seam_mode: "simple",
        mask_behavior: "transparent",
        seam_priority_weight: 1,
        seam_smoothness_weight: 0.1,
        seam_levels: 1,
        blend: "feather",
        wb_kelvin: 5500,
        wb_tint: 0,
        zero_overlap: false,
      },
      metadata_placement: {
        enabled: true,
        already_positioned_mode: "auto",
        detected_already_positioned: false,
        detection_reason: null,
        auto_level: true,
        images: {},
        ...metadataPlacement,
      },
      editor: { projection: "spherical", output_width: 2048, output_height: 1024 },
    },
  } as unknown as ProjectStateResponse;
}

function renderPanel(projectState: ProjectStateResponse) {
  function Seed() {
    const setProjectState = useAppStore((store) => store.setProjectState);
    React.useEffect(() => {
      setProjectState(projectState);
    }, [setProjectState]);
    return null;
  }

  return render(
    <I18nProvider>
      <AppStoreProvider>
        <DialogsProvider>
          <Seed />
          <ProjectSettingsPanel />
        </DialogsProvider>
      </AppStoreProvider>
    </I18nProvider>,
  );
}

describe("ProjectSettingsPanel auto-level toggle (ADR-0017)", () => {
  it("opts in to image lines only when the master auto-level control is on", async () => {
    renderPanel(projectStateFixture());
    const checkbox = screen.getByRole("checkbox", { name: "Use image lines for auto-level" });
    expect(checkbox).not.toBeChecked();
    mockedInvoke.mockResolvedValueOnce(projectStateFixture({ level_from_lines: true }));
    fireEvent.click(checkbox);
    await waitFor(() => expect(checkbox).toBeChecked());
    expect(mockedInvoke).toHaveBeenCalledWith("project_set_metadata_placement_level_from_lines", {
      enabled: true,
    });

    mockedInvoke.mockResolvedValueOnce(
      projectStateFixture({ auto_level: false, level_from_lines: true }),
    );
    fireEvent.click(
      screen.getByRole("checkbox", {
        name: "Level the horizon using orientation metadata (auto-level)",
      }),
    );
    await waitFor(() => expect(checkbox).toBeDisabled());
  });

  it("reads the persisted auto_level default and routes the toggle through project_set_metadata_placement_auto_level", async () => {
    const initial = projectStateFixture();
    renderPanel(initial);

    // Default true (serde default_true): the checkbox reads checked.
    const checkbox = screen.getByRole("checkbox", {
      name: "Level the horizon using orientation metadata (auto-level)",
    });
    expect(checkbox).toBeChecked();

    const toggled = projectStateFixture({ auto_level: false });
    mockedInvoke.mockImplementation(((cmd: string) => {
      if (cmd === "project_set_metadata_placement_auto_level") {
        return Promise.resolve(toggled);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    }) as typeof appInvoke);

    fireEvent.click(checkbox);

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_metadata_placement_auto_level", {
        enabled: false,
      });
    });
    // The applied project state drives the checkbox back.
    await waitFor(() => {
      expect(
        screen.getByRole("checkbox", {
          name: "Level the horizon using orientation metadata (auto-level)",
        }),
      ).not.toBeChecked();
    });
  });

  it("re-enabling sends enabled: true for a project persisted with auto_level false", async () => {
    renderPanel(projectStateFixture({ auto_level: false }));

    const checkbox = screen.getByRole("checkbox", {
      name: "Level the horizon using orientation metadata (auto-level)",
    });
    expect(checkbox).not.toBeChecked();

    const reEnabled = projectStateFixture({ auto_level: true });
    mockedInvoke.mockImplementation((() => Promise.resolve(reEnabled)) as typeof appInvoke);

    fireEvent.click(checkbox);
    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_metadata_placement_auto_level", {
        enabled: true,
      });
    });
  });
});

describe("ProjectSettingsPanel IPC arg contract", () => {
  it("sends photometric edits under the canonical settings key", async () => {
    const initial = projectStateFixture();
    renderPanel(initial);

    const persisted = projectStateFixture();
    (persisted.project as { photometric: { exposure_comp: string } }).photometric.exposure_comp =
      "off";
    mockedInvoke.mockImplementation(((cmd: string) => {
      if (cmd === "project_set_photometric") {
        return Promise.resolve(persisted);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    }) as typeof appInvoke);

    fireEvent.click(
      screen.getByRole("checkbox", { name: "Perform automatic exposure and color adjustment" }),
    );

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_photometric", {
        settings: expect.objectContaining({ exposure_comp: "off" }),
      });
    });
  });

  it("sends optimize edits under the canonical settings key", async () => {
    const initial = projectStateFixture();
    renderPanel(initial);

    const persisted = projectStateFixture();
    (persisted.project as { optimize: unknown }).optimize = { optimize_poses: false };
    mockedInvoke.mockImplementation(((cmd: string) => {
      if (cmd === "project_set_optimize") {
        return Promise.resolve(persisted);
      }
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    }) as typeof appInvoke);

    fireEvent.click(screen.getByRole("checkbox", { name: "Optimize project" }));

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("project_set_optimize", {
        settings: expect.objectContaining({ optimize_poses: false }),
      });
    });
  });
});
