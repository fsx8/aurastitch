import { fireEvent, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { ProjectSelection } from "./plugins-adapters/types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../../tauriDialogs", () => ({
  pickSaveFile: vi.fn(async () => "/tmp/plugins.json"),
}));

import { invoke } from "@tauri-apps/api/core";
import { renderWithI18n } from "../../test/renderWithI18n";
import { PluginsAdaptersPanel } from "./PluginsAdaptersPanel";

function selection(): ProjectSelection {
  return {
    photometric: {
      exposure_comp: "on",
      exposure_mode: "scalar",
      seam: "content_aware",
      seam_mode: "simple",
      mask_behavior: "transparent",
      seam_priority_weight: 1,
      seam_smoothness_weight: 1,
      seam_levels: 4,
      blend: "feather",
      wb_kelvin: 6500,
      wb_tint: 0,
      zero_overlap: false,
    },
    control_point_assistant: {
      exclude_from_mask_red: false,
      mask_red_threshold: 128,
      exclusion_rects: {},
      missing_pairs_cap: 80,
      sensitivity_preset: "default",
      generator_plugin: null,
    },
  };
}

describe("PluginsAdaptersPanel", () => {
  beforeEach(() => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockReset();
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "plugins_inventory") {
        return Promise.resolve({
          items: [
            {
              kind: "cpgen",
              id: "cpgen:external-json-v1",
              available: true,
              status: "ok",
              deterministic_ready: true,
              selected_by_project: false,
              capabilities: ["external"],
              tool_ids: ["cpgen-json"],
              tool_statuses: [],
            },
          ],
        });
      }
      if (cmd === "adapters_status") {
        return Promise.resolve({
          user_config_path: "/tmp/adapters.user.json",
          project_config_path: "/tmp/project/.aurastitch/adapters.json",
          user_config: {
            version: 1,
            allow_nondeterministic: false,
            tools: {
              "cpgen-json": {
                executable: "/usr/local/bin/cpgen-json",
                pinned_version: "1.2.3",
                version_args: ["--version"],
              },
            },
          },
          project_versions: { "cpgen-json": "1.2.4" },
          allow_nondeterministic: false,
          ignored_project_settings: ["tool 'enblend': a project cannot choose which program runs"],
        });
      }
      if (cmd === "adapters_save_user_config") {
        return Promise.resolve({
          user_config_path: "/tmp/adapters.user.json",
          project_config_path: "/tmp/project/.aurastitch/adapters.json",
          user_config: args?.config,
          project_versions: {},
          allow_nondeterministic: args?.config.allow_nondeterministic,
          ignored_project_settings: [],
        });
      }
      if (cmd === "project_set_control_point_assistant") {
        return Promise.resolve({
          preferences: {
            version: 1,
            hooks: {
              enabled: false,
              acknowledged_risks: false,
              allow_user_config: true,
              allow_project_config: true,
            },
          },
        });
      }
      return Promise.resolve(null);
    });
  });

  it("persists selected cp generator adapter", async () => {
    const onUpdateState = vi.fn();
    renderWithI18n(
      <PluginsAdaptersPanel
        project={selection()}
        onUpdateState={onUpdateState}
        onConfirm={vi.fn(async () => true)}
        onError={() => {}}
      />,
    );

    await screen.findByRole("option", { name: "cpgen:external-json-v1" });
    const selects = screen.getAllByRole("combobox");
    fireEvent.change(selects[1], { target: { value: "cpgen:external-json-v1" } });

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "project_set_control_point_assistant",
        expect.objectContaining({ generator_plugin: "cpgen:external-json-v1" }),
      ),
    );
    expect(onUpdateState).toHaveBeenCalled();
  });

  it("saves the settings of the user and shows what the project may not set", async () => {
    renderWithI18n(
      <PluginsAdaptersPanel
        project={selection()}
        onUpdateState={() => {}}
        onConfirm={vi.fn(async () => true)}
        onError={() => {}}
      />,
    );

    expect(await screen.findByRole("status")).toHaveTextContent(
      "tool 'enblend': a project cannot choose which program runs",
    );
    expect(screen.getByText("This project requires version 1.2.4")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save adapter pins" }));

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("adapters_save_user_config", {
        config: {
          version: 1,
          allow_nondeterministic: false,
          tools: {
            "cpgen-json": {
              executable: "/usr/local/bin/cpgen-json",
              pinned_version: "1.2.3",
              version_args: ["--version"],
            },
          },
        },
      });
    });
  });
});
