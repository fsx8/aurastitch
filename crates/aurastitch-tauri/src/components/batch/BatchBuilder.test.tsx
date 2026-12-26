import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { I18nProvider } from "../../i18n";
import { BatchBuilder } from "./BatchBuilder";

function plan() {
  return {
    input_dir: "/tmp/in",
    pattern: "*.jpg",
    recursive: true,
    manifest: {
      version: 1,
      config: {
        version: 1,
        mode: "exif_time",
        pano_gap_seconds: 30,
        clock_drift_seconds: 2,
        naive_time_zone: "utc",
        min_images: 2,
        anchor_slot: null,
        filename_prefix_delimiters: "_-",
        bracket_size_override: null,
        bracket_span_seconds: 5,
      },
      groups: [
        {
          id: "g1",
          name: null,
          capture_time: "2026-03-08T10:00:00Z",
          slots: { cam0: ["a.jpg", "b.jpg"] },
          brackets: [],
        },
      ],
      unassigned: [{ path: "x.jpg", reason: "missing_or_unparseable_capture_time" }],
      warnings: ["group g1 missing slots: cam1"],
    },
    diagnostics: {
      version: 1,
      events: [
        { kind: "assigned", group_id: "g1", image: "a.jpg", slot: "cam0", message: "assigned" },
      ],
    },
    jobs: [
      {
        group_id: "g1",
        name_hint: "pano_000001",
        inputs_abs: ["/tmp/in/a.jpg", "/tmp/in/b.jpg"],
        bracket_ids_by_rel: {},
      },
    ],
  };
}

describe("BatchBuilder", () => {
  beforeEach(() => {
    (invoke as any).mockReset();
  });

  it("runs grouping preview and renders groups", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "batch_builder_plan") return Promise.resolve(plan());
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilder />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Choose folder" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("dialog_open_folder", expect.anything()),
    );

    fireEvent.click(screen.getByRole("button", { name: "Preview grouping" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_plan",
        expect.objectContaining({ input_dir: "/tmp/in" }),
      ),
    );
    expect(await screen.findByText(/1 groups, 1 unassigned/i)).toBeInTheDocument();
    expect(screen.getByText(/2026-03-08T10:00:00Z/i)).toBeInTheDocument();
  });

  it("exports and imports manifests", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "batch_builder_plan") return Promise.resolve(plan());
      if (cmd === "batch_builder_manifest_write") return Promise.resolve(null);
      if (cmd === "batch_builder_manifest_read") return Promise.resolve(plan());
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/manifest.json");
      if (cmd === "dialog_open_files") return Promise.resolve(["/tmp/manifest.json"]);
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilder />
      </I18nProvider>,
    );

    // Seed plan.
    fireEvent.change(screen.getByPlaceholderText("/path/to/folder"), {
      target: { value: "/tmp/in" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Preview grouping" }));
    await screen.findByRole("button", { name: "Export" });

    fireEvent.click(screen.getByRole("button", { name: "Export" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_manifest_write",
        expect.objectContaining({ manifest_path: "/tmp/manifest.json" }),
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_manifest_read",
        expect.objectContaining({ manifest_path: "/tmp/manifest.json" }),
      ),
    );
  });

  it("can save grouping config as a preset", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "batch_builder_plan") return Promise.resolve(plan());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilder />
      </I18nProvider>,
    );

    fireEvent.change(screen.getByLabelText("preset-name"), { target: { value: "MyPreset" } });
    fireEvent.click(screen.getByLabelText("preset-save"));
    expect(JSON.parse(localStorage.getItem("as_batch_builder_presets_v1") ?? "[]").length).toBe(1);
  });

  it("lets users choose the target slot for manual assignments", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "batch_builder_plan") {
        const res = plan();
        (res.manifest.groups[0] as any).slots = { cam0: ["a.jpg"], cam1: [] };
        (res.manifest.groups[0] as any).brackets = [{ id: "br1", images: ["a.jpg", "x.jpg"] }];
        return Promise.resolve(res);
      }
      if (cmd === "batch_builder_manifest_write") return Promise.resolve(null);
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/manifest.json");
      return Promise.reject(new Error(`unexpected ${cmd} ${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <BatchBuilder />
      </I18nProvider>,
    );

    fireEvent.change(screen.getByPlaceholderText("/path/to/folder"), {
      target: { value: "/tmp/in" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Preview grouping" }));
    await screen.findByRole("button", { name: "Export" });

    fireEvent.change(screen.getByLabelText("assign-slot-x.jpg"), { target: { value: "cam1" } });
    fireEvent.click(screen.getByLabelText("assign-unassigned"));
    fireEvent.click(screen.getByRole("button", { name: "Export" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_manifest_write",
        expect.objectContaining({
          manifest: expect.objectContaining({
            groups: [
              expect.objectContaining({
                slots: { cam0: ["a.jpg"], cam1: ["x.jpg"] },
                capture_time: null,
              }),
            ],
          }),
        }),
      );
    });
  });

  it("removes a group when its last image is manually unassigned", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string, args?: any) => {
      if (cmd === "batch_builder_plan") {
        const res = plan();
        res.manifest.groups[0].slots = { cam0: ["a.jpg"] };
        res.manifest.groups[0].brackets = [];
        res.jobs = [
          {
            group_id: "g1",
            name_hint: "pano_000001",
            inputs_abs: ["/tmp/in/a.jpg"],
            bracket_ids_by_rel: {},
          },
        ];
        return Promise.resolve(res);
      }
      if (cmd === "batch_builder_manifest_write") return Promise.resolve(null);
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/manifest.json");
      return Promise.reject(new Error(`unexpected ${cmd} ${JSON.stringify(args)}`));
    });

    render(
      <I18nProvider>
        <BatchBuilder />
      </I18nProvider>,
    );

    fireEvent.change(screen.getByPlaceholderText("/path/to/folder"), {
      target: { value: "/tmp/in" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Preview grouping" }));
    await screen.findByLabelText("unassign-image");

    fireEvent.click(screen.getByLabelText("unassign-image"));
    fireEvent.click(screen.getByRole("button", { name: "Export" }));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_manifest_write",
        expect.objectContaining({
          manifest: expect.objectContaining({
            groups: [],
            unassigned: expect.arrayContaining([{ path: "a.jpg", reason: "manual_unassigned" }]),
          }),
        }),
      );
    });
  });
});
