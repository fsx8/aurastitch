import { fireEvent, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../../tauriDialogs", () => ({
  pickOpenFile: vi.fn(async () => []),
  pickSaveFile: vi.fn(async () => null),
}));

import { invoke } from "@tauri-apps/api/core";
import { renderWithI18n } from "../../test/renderWithI18n";
import { ExternalToolsPanel } from "./ExternalToolsPanel";

describe("ExternalToolsPanel", () => {
  beforeEach(() => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockReset();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "external_tools_get_config") {
        return Promise.resolve({
          config_path: "/tmp/external_tools.json",
          data: {
            version: 1,
            editors: [],
            presets: [
              {
                id: "preset_1",
                name: "Preset 1",
                editor_id: null,
                out_dir: "exports/out",
                open: "output",
                kind: { type: "final", format: "png", handoff_manifest: true },
              },
            ],
          },
        });
      }
      if (cmd === "roundtrip_reimport_handoff") {
        return Promise.resolve({ version: 1, manifest: "ok" });
      }
      return Promise.resolve(null);
    });
  });

  it("requires a fresh preview before enabling apply reimport", async () => {
    renderWithI18n(
      <ExternalToolsPanel
        projectPath="/tmp/project/project.json"
        onError={() => {}}
        onProjectMutated={vi.fn(async () => {})}
      />,
    );

    const applyButton = await screen.findByRole("button", { name: "Apply reimport" });
    expect(applyButton).toBeDisabled();

    fireEvent.change(screen.getByPlaceholderText("/path/to/handoff.json"), {
      target: { value: "/tmp/out.handoff.json" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Preview mapping" }));

    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "roundtrip_reimport_handoff",
        expect.objectContaining({
          manifest_path: "/tmp/out.handoff.json",
          dry_run: true,
        }),
      ),
    );
    await waitFor(() => expect(applyButton).not.toBeDisabled());

    fireEvent.change(screen.getByPlaceholderText("Optional edited file override"), {
      target: { value: "/tmp/edited.png" },
    });
    await waitFor(() => expect(applyButton).toBeDisabled());
  });
});
