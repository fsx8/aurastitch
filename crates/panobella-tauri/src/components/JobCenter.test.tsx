import { fireEvent, screen } from "@testing-library/react";
import React from "react";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import { renderWithI18n } from "../test/renderWithI18n";
import { JobCenter, type JobDetail, type JobSummary } from "./JobCenter";

beforeEach(() => {
  const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
  invokeMock.mockReset();
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === "external_tools_get_config") {
      return Promise.resolve({ data: { editors: [{ id: "ps", name: "Photoshop" }] } });
    }
    return Promise.resolve(null);
  });
});

describe("JobCenter", () => {
  it("invokes open actions for a completed job output", () => {
    const jobs: JobSummary[] = [
      {
        id: "j1",
        kind: "export",
        status: "succeeded",
        progress: 1,
        started_at: "2026-01-01T00:00:00Z",
        finished_at: "2026-01-01T00:00:01Z",
        message: null,
      },
    ];

    const detail: JobDetail = {
      job: jobs[0],
      logs: [],
      result_json: JSON.stringify({
        output_path: "/tmp/out/panorama.tif",
      }),
    };

    renderWithI18n(
      <JobCenter
        jobs={jobs}
        selectedJobId={"j1"}
        onSelect={() => {}}
        onCancel={() => {}}
        detail={detail}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open output" }));
    expect(invoke).toHaveBeenCalledWith("open_path", { path: "/tmp/out/panorama.tif" });

    fireEvent.click(screen.getByRole("button", { name: "Open containing folder" }));
    expect(invoke).toHaveBeenCalledWith("open_containing_folder", {
      path: "/tmp/out/panorama.tif",
    });
  });

  it("surfaces open-action failures", async () => {
    const invokeMock = invoke as unknown as ReturnType<typeof vi.fn>;
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "external_tools_get_config") {
        return Promise.resolve({ data: { editors: [{ id: "ps", name: "Photoshop" }] } });
      }
      if (cmd === "external_tools_open_path") {
        return Promise.reject(new Error("open failed"));
      }
      return Promise.resolve(null);
    });

    const jobs: JobSummary[] = [
      {
        id: "j1",
        kind: "export",
        status: "succeeded",
        progress: 1,
        started_at: "2026-01-01T00:00:00Z",
        finished_at: "2026-01-01T00:00:01Z",
        message: null,
      },
    ];

    const detail: JobDetail = {
      job: jobs[0],
      logs: [],
      result_json: JSON.stringify({
        output_path: "/tmp/out/panorama.tif",
      }),
    };

    renderWithI18n(
      <JobCenter
        jobs={jobs}
        selectedJobId={"j1"}
        onSelect={() => {}}
        onCancel={() => {}}
        detail={detail}
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: "Open in editor" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("open failed");
  });
});
