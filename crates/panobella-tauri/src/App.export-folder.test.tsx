import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

describe("export of a never-saved project", () => {
  it("asks for a folder when the photos' folder takes no files", async () => {
    invokeMock.mockImplementation((cmd: string, args?: { out_dir: string | null }) => {
      if (cmd === "project_get") {
        return Promise.resolve(makeState([{ path: "/card/a.jpg" }, { path: "/card/b.jpg" }]));
      }
      if (cmd === "job_start_create") {
        return args?.out_dir
          ? Promise.resolve("job-1")
          : Promise.reject("export_folder_not_writable");
      }
      if (cmd === "dialog_open_folder") return Promise.resolve("/home/out");
      if (cmd === "jobs_list" || cmd === "recipes_list_builtin") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const creates = () => invokeMock.mock.calls.filter(([cmd]) => cmd === "job_start_create");

    renderApp();
    fireEvent.click(await screen.findByRole("button", { name: "Open Create Panorama panel" }));
    await screen.findByRole("heading", { name: "Create Panorama" });
    const button = screen.getByRole("button", { name: "Create Panorama" });
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    await waitFor(() => expect(creates()).toHaveLength(2));
    expect(creates()[1][1]).toMatchObject({ out_path: null, out_dir: "/home/out" });
  });
});
