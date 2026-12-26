import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { I18nProvider } from "../../i18n";
import { HelpWindow } from "./HelpWindow";

describe("HelpWindow (compatibility)", () => {
  beforeEach(() => {
    (invoke as ReturnType<typeof vi.fn>).mockReset();
  });

  it("renders compatibility matrix JSON as a searchable view inside the window frame", async () => {
    const matrix = {
      schema_version: 1,
      releases: [
        {
          app_version: "0.1.0",
          status: "unreleased",
          outputs: { formats: ["png", "jpeg"], legacy_formats: ["qtvr.mov"] },
          interop: {
            panotools: { formats: ["pto"], ptgui_versions: ["12+"], hugin_versions: ["2020+"] },
          },
          validation: {
            cli_command: "aurastitch validate",
            report_schema: "ValidationReportV1",
            checks: ["structural"],
          },
        },
      ],
    };
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string, args?: Record<string, unknown>) => {
      if (cmd === "help_get_page") {
        return Promise.resolve({
          doc_path: args?.doc_path ?? "",
          resolved_path: "embedded",
          markdown: JSON.stringify(matrix),
          online_url: null,
        });
      }
      if (cmd === "help_get_asset_base64") return Promise.reject(new Error("no asset"));
      if (cmd === "open_external") return Promise.resolve(null);
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <HelpWindow
          helpId={"help.compatibility_matrix" as never}
          frame={{ open: true, x: 10, y: 10, width: 640, height: 480, z: 1 }}
          topZ={1}
          onFocus={() => {}}
          onClose={() => {}}
          onMove={() => {}}
          onResize={() => {}}
          onNavigateToHelpId={() => {}}
        />
      </I18nProvider>,
    );

    expect(await screen.findByText(/Compatibility Matrix/i)).toBeInTheDocument();
    expect(screen.getByText(/png, jpeg/i)).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("compat-search"), { target: { value: "qtvr" } });
    await waitFor(() => {
      expect(screen.getByText(/qtvr\.mov/i)).toBeInTheDocument();
    });
  });
});
