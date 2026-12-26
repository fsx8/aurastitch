import { fireEvent, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { renderWithI18n } from "../../test/renderWithI18n";
import { HooksSettingsPanel } from "./HooksSettingsPanel";

describe("HooksSettingsPanel", () => {
  beforeEach(() => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockReset();
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "hooks_status") {
        return Promise.resolve({
          runtime_enabled: false,
          acknowledged_risks: false,
          allow_user_config: true,
          allow_project_config: true,
          user: { path: "/tmp/hooks.json", exists: false },
          project: {
            path: "/tmp/project/.aurastitch/hooks.json",
            exists: true,
            enabled: true,
            pre_hooks: 1,
            post_hooks: 0,
          },
        });
      }
      if (cmd === "hooks_preview_test") {
        return Promise.resolve({ stage: "pre", entries: [{ hook_id: "pre_hook" }] });
      }
      return Promise.resolve(null);
    });
  });

  it("previews hook tests after saving preferences", async () => {
    const onSave = vi.fn(async () => {});
    renderWithI18n(
      <HooksSettingsPanel
        projectPath="/tmp/project/project.json"
        hooks={{
          enabled: true,
          acknowledged_risks: true,
          allow_user_config: true,
          allow_project_config: true,
        }}
        onChange={() => {}}
        onSave={onSave}
        onError={() => {}}
      />,
    );

    fireEvent.click(await screen.findByRole("button", { name: "Preview test" }));
    await waitFor(() => expect(onSave).toHaveBeenCalled());
    expect(invoke).toHaveBeenCalledWith("hooks_preview_test", { stage: "pre" });
    expect(await screen.findByText(/pre_hook/)).toBeTruthy();
  });
});
