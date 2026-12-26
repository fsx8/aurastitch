import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { I18nProvider } from "../../i18n";
import { DiagnosticsCenter } from "./DiagnosticsCenter";

describe("DiagnosticsCenter", () => {
  beforeEach(() => {
    (invoke as any).mockReset();
  });

  it("opens a validation report and renders issues", async () => {
    const report = {
      schema_version: 1,
      app_version: "0.1.0",
      summary: { files_total: 1, files_ok: 0, errors: 1, warnings: 0 },
      files: [
        {
          path: "/tmp/out.pano.jpg",
          kind: "jpeg",
          bytes: 12,
          ok: false,
          issues: [{ severity: "error", code: "missing_xmp", message: "missing GPano tags" }],
        },
      ],
    };

    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_files") return Promise.resolve(["/tmp/report.json"]);
      if (cmd === "read_text_file") return Promise.resolve(JSON.stringify(report));
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    const helpSpy = vi.fn();
    render(
      <I18nProvider>
        <DiagnosticsCenter onOpenHelp={helpSpy} />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: /open validation report/i }));
    expect(await screen.findByText(/missing GPano tags/i)).toBeInTheDocument();
    expect(screen.getAllByText(/Suggested next steps/i).length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: /compatibility matrix/i }));
    expect(helpSpy).toHaveBeenCalledWith("help.compatibility_matrix");
  });

  it("filters by severity", async () => {
    const report = {
      schema_version: 1,
      summary: { files_total: 1, files_ok: 0, errors: 0, warnings: 1 },
      files: [
        {
          path: "/tmp/a.png",
          kind: "png",
          bytes: 12,
          ok: false,
          issues: [{ severity: "warning", code: "missing_icc", message: "missing ICC" }],
        },
      ],
    };
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_files") return Promise.resolve(["/tmp/report.json"]);
      if (cmd === "read_text_file") return Promise.resolve(JSON.stringify(report));
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <DiagnosticsCenter onOpenHelp={() => {}} />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: /open validation report/i }));
    expect(await screen.findByText(/missing ICC/i)).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("validation-severity"), { target: { value: "error" } });
    await waitFor(() => {
      expect(screen.queryByText(/missing ICC/i)).toBeNull();
    });
  });
});
