import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { I18nProvider } from "../../i18n";
import { BatchBuilderWizard } from "./BatchBuilderWizard";
import {
  DETECTION_MODES,
  DEFAULT_CONTENT_GAP_MULTIPLE,
  EMPTY_TEMPLATE_PATH,
  groupFromManualSelection,
  isEmptyTemplatePath,
  loadRecentTemplates,
  moveGroup,
  moveImage,
  removeGroup,
  removeImage,
  renameGroup,
  sortPaths,
  uniqueGroupName,
  type DetectGroupsResponse,
} from "./batchBuilderWizardModel";

function detectResponse(): DetectGroupsResponse {
  return {
    input_dir: "/tmp/in",
    pattern: "*.jpg",
    recursive: true,
    mode: "fixed_count",
    fixed_count: 2,
    min_images: 2,
    content_gap_multiple: 3,
    groups: [
      { name: "c1", images: ["/tmp/in/c1.jpg", "/tmp/in/c2.jpg"] },
      { name: "c3", images: ["/tmp/in/c3.jpg", "/tmp/in/c4.jpg"] },
    ],
    unassigned: [{ path: "/tmp/in/stray.jpg", reason: "remainder_too_small" }],
    warnings: [],
  };
}

describe("BatchBuilderWizard model", () => {
  const g = (name: string, images: string[]) => ({ name, images });

  it("sorts and dedups manual picks deterministically", () => {
    expect(sortPaths(["/b.jpg", "/a.jpg", "/b.jpg"])).toEqual(["/a.jpg", "/b.jpg"]);
  });

  it("manual selection creates one uniquely named group with sorted images", () => {
    const existing = [g("a1", ["/a1.jpg"])];
    const { groups, addedGroup } = groupFromManualSelection(["/b2.jpg", "/b1.jpg"], existing);
    expect(groups).toHaveLength(2);
    expect(addedGroup.name).toBe("b1");
    expect(addedGroup.images).toEqual(["/b1.jpg", "/b2.jpg"]);
  });

  it("suffixes colliding manual group names", () => {
    const existing = [g("pano", ["/a.jpg"])];
    expect(uniqueGroupName("pano", existing)).toBe("pano-2");
    expect(uniqueGroupName("other", existing)).toBe("other");
  });

  it("removeImage drops a group that lost its last image", () => {
    const groups = [g("one", ["/a.jpg"]), g("two", ["/b.jpg", "/c.jpg"])];
    const next = removeImage(groups, 1, 0);
    expect(next).toHaveLength(2);
    expect(next[1].images).toEqual(["/c.jpg"]);
    expect(removeImage(groups, 0, 0)).toHaveLength(1);
  });

  it("moveGroup and moveImage swap within bounds and ignore out-of-range moves", () => {
    const groups = [g("a", ["1"]), g("b", ["2"])];
    expect(moveGroup(groups, 0, 1).map((x) => x.name)).toEqual(["b", "a"]);
    expect(moveGroup(groups, 5, 0)).toEqual(groups);
    expect(moveImage([g("a", ["1", "2"])], 0, 1, 0)[0].images).toEqual(["2", "1"]);
    expect(moveImage([g("a", ["1"])], 0, 0, 3)[0].images).toEqual(["1"]);
  });

  it("renameGroup only touches the targeted group", () => {
    const groups = [g("a", []), g("b", [])];
    expect(renameGroup(groups, 1, "renamed")[1].name).toBe("renamed");
    expect(renameGroup(groups, 1, "renamed")[0].name).toBe("a");
  });

  it("recent templates tolerate missing or malformed storage", () => {
    expect(loadRecentTemplates(null)).toEqual([]);
    expect(loadRecentTemplates("not json")).toEqual([]);
    expect(loadRecentTemplates(JSON.stringify(["/t.json", 3, "/u.json"]))).toEqual([
      "/t.json",
      "/u.json",
    ]);
  });

  it("exposes the detection modes and recognizes the empty-template sentinel", () => {
    expect(DETECTION_MODES).toEqual(["fixed_count", "content"]);
    expect(DEFAULT_CONTENT_GAP_MULTIPLE).toBe(3);
    expect(isEmptyTemplatePath(EMPTY_TEMPLATE_PATH)).toBe(true);
    expect(isEmptyTemplatePath("/tmp/template.json")).toBe(false);
    expect(isEmptyTemplatePath("")).toBe(false);
  });
});

describe("BatchBuilderWizard", () => {
  beforeEach(() => {
    (invoke as any).mockReset();
    localStorage.clear();
  });

  it("detects panoramas in a folder and renders the editable groups table", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_detect_groups",
        expect.objectContaining({
          input_dir: "/tmp/in",
          pattern: "*.jpg",
          fixed_count: 2,
          min_images: 2,
          mode: "fixed_count",
          content_gap_multiple: 3,
        }),
      ),
    );
    expect(await screen.findByText("c2.jpg")).toBeInTheDocument();
    expect(screen.getByText("c4.jpg")).toBeInTheDocument();
    // One "{count} images" cell per detected group.
    expect(screen.getAllByText("2 images")).toHaveLength(2);
    // The engine's remainder image is surfaced as left out.
    expect(screen.getByText(/1 image/i)).toBeInTheDocument();
  });

  it("edits the table: removing both images of a group removes the group", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await screen.findByText("c2.jpg");

    // Remove the second group entirely via its header control.
    fireEvent.click(screen.getByRole("button", { name: "Remove group 2" }));
    expect(screen.queryByText("c4.jpg")).not.toBeInTheDocument();

    // Remove one image from the remaining group; the group survives.
    fireEvent.click(screen.getByRole("button", { name: "Remove image c1.jpg from group 1" }));
    expect(screen.queryByText("c1.jpg")).not.toBeInTheDocument();
    expect(screen.getByText("c2.jpg")).toBeInTheDocument();
    expect(screen.getByText("1 images")).toBeInTheDocument();
  });

  it("reorders groups with the move controls", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await screen.findByText("c2.jpg");

    const first = screen.getByLabelText("Group 1 name") as HTMLInputElement;
    expect(first.value).toBe("c1");
    fireEvent.click(screen.getByRole("button", { name: "Move group 2 up" }));
    expect((screen.getByLabelText("Group 1 name") as HTMLInputElement).value).toBe("c3");
  });

  it("generates projects from the groups and persists the wizard options", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") {
        return Promise.resolve(
          invokeMock.mock.calls.some(([c]: [string]) => c === "batch_builder_detect_groups")
            ? "/tmp/out"
            : "/tmp/in",
        );
      }
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      if (cmd === "dialog_open_files") return Promise.resolve(["/tmp/template.json"]);
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/batch.json");
      if (cmd === "batch_builder_generate_projects") {
        return Promise.resolve({
          version: 1,
          state_path: "/tmp/batch.json",
          output_dir: "/tmp/out",
          jobs: [
            {
              name: "c1",
              project_path: "/tmp/out/c1/project.json",
              output_dir: "/tmp/out/c1",
              inputs: 2,
            },
          ],
          summary_path: "/tmp/out/batch_builder_summary.json",
        });
      }
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });
    const onOpenBatchStitcher = vi.fn();

    render(
      <I18nProvider>
        <BatchBuilderWizard onOpenBatchStitcher={onOpenBatchStitcher} />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await screen.findByText("c2.jpg");

    fireEvent.click(screen.getAllByRole("button", { name: "Browse…" })[0]);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("dialog_open_files", expect.anything()),
    );
    fireEvent.click(screen.getAllByRole("button", { name: "Browse…" })[1]);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("dialog_save_file", expect.anything()),
    );

    // "Send to Batch Stitcher" opts into the navigation after generate.
    fireEvent.click(
      screen.getByRole("checkbox", { name: "Send the generated Batch List to the Batch Stitcher" }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Generate projects" }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_generate_projects",
        expect.objectContaining({
          template_path: "/tmp/template.json",
          out_dir: "/tmp/out",
          state_path: "/tmp/batch.json",
          groups: [
            { name: "c1", images: ["/tmp/in/c1.jpg", "/tmp/in/c2.jpg"] },
            { name: "c3", images: ["/tmp/in/c3.jpg", "/tmp/in/c4.jpg"] },
          ],
          options: {
            run_align_before: true,
            delete_project_after: false,
            use_empty_template: false,
          },
        }),
      ),
    );
    expect(await screen.findByText(/Generated 1 projects/i)).toBeInTheDocument();
    expect(onOpenBatchStitcher).toHaveBeenCalledTimes(1);
    // The picked template lands in the recents memory.
    expect(
      JSON.parse(localStorage.getItem("as_batch_builder_recent_templates_v1") ?? "[]"),
    ).toEqual(["/tmp/template.json"]);
  });

  it("detects panoramas by content with the configured gap multiple", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );

    // Default step 1 is fixed-count: the per-panorama count input shows and
    // the content threshold input does not.
    expect(screen.getByLabelText("Images per panorama (fixed count)")).toBeInTheDocument();
    expect(
      screen.queryByLabelText("Split gap multiple of the median interval"),
    ).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Detection mode"), {
      target: { value: "content" },
    });
    expect(screen.queryByLabelText("Images per panorama (fixed count)")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Split gap multiple of the median interval"), {
      target: { value: "4" },
    });

    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_detect_groups",
        expect.objectContaining({
          mode: "content",
          content_gap_multiple: 4,
        }),
      ),
    );
    await screen.findByText("c2.jpg");
  });

  it("keeps Generate disabled until groups, template and batch-list path exist", async () => {
    // Seed the template recents so the template select offers a real option.
    localStorage.setItem(
      "as_batch_builder_recent_templates_v1",
      JSON.stringify(["/tmp/template.json"]),
    );
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") return Promise.resolve("/tmp/in");
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );

    const generate = screen.getByRole("button", { name: "Generate projects" });
    expect(generate).toBeDisabled();

    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await screen.findByText("c2.jpg");
    expect(generate).toBeDisabled();

    fireEvent.change(screen.getByLabelText("Batch list save path"), {
      target: { value: "/tmp/batch.json" },
    });
    fireEvent.change(screen.getByLabelText("Use template"), {
      target: { value: "/tmp/template.json" },
    });
    expect(generate).not.toBeDisabled();

    // The align radio flips the persisted option; the delete checkbox is
    // stored verbatim on the generated jobs (runner no-op for now).
    fireEvent.click(
      screen.getByRole("radio", {
        name: "Will not run Align Images; stitch exactly like the template",
      }),
    );
    fireEvent.click(
      screen.getByRole("checkbox", { name: "Delete project files after batch processing" }),
    );
    fireEvent.click(generate);
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_generate_projects",
        expect.objectContaining({
          options: {
            run_align_before: false,
            delete_project_after: true,
            use_empty_template: false,
          },
        }),
      ),
    );
  });

  it("generates from the built-in empty template without a template file", async () => {
    const invokeMock = invoke as any;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "dialog_open_folder") {
        return Promise.resolve(
          invokeMock.mock.calls.some(([c]: [string]) => c === "batch_builder_detect_groups")
            ? "/tmp/out"
            : "/tmp/in",
        );
      }
      if (cmd === "batch_builder_detect_groups") return Promise.resolve(detectResponse());
      if (cmd === "dialog_save_file") return Promise.resolve("/tmp/batch.json");
      if (cmd === "batch_builder_generate_projects") {
        return Promise.resolve({
          version: 1,
          state_path: "/tmp/batch.json",
          output_dir: "/tmp/out",
          jobs: [
            {
              name: "c1",
              project_path: "/tmp/out/c1/project.json",
              output_dir: "/tmp/out/c1",
              inputs: 2,
            },
          ],
          summary_path: "/tmp/out/batch_builder_summary.json",
        });
      }
      return Promise.reject(new Error(`unexpected ${cmd}`));
    });

    render(
      <I18nProvider>
        <BatchBuilderWizard />
      </I18nProvider>,
    );

    fireEvent.click(screen.getByRole("button", { name: "Detect panoramas" }));
    await screen.findByText("c2.jpg");

    // Pick the built-in empty template straight from the select.
    fireEvent.change(screen.getByLabelText("Use template"), {
      target: { value: "__empty_template__" },
    });
    fireEvent.change(screen.getByLabelText("Batch list save path"), {
      target: { value: "/tmp/batch.json" },
    });
    const generate = screen.getByRole("button", { name: "Generate projects" });
    expect(generate).not.toBeDisabled();
    fireEvent.click(generate);

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith(
        "batch_builder_generate_projects",
        expect.objectContaining({
          template_path: "",
          options: {
            run_align_before: true,
            delete_project_after: false,
            use_empty_template: true,
          },
        }),
      ),
    );
    expect(await screen.findByText(/Generated 1 projects/i)).toBeInTheDocument();
  });
});
