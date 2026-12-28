import { fireEvent, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vite-plus/test";
import { invokeMock, makeState, renderApp } from "./test/appTestHarness";

describe("files opened from Finder", () => {
  it("opens them like File > Open, and asks before dropping unsaved changes", async () => {
    let pending: string | null = "/shoot/first.panobella.json";
    let session = makeState([]);
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === "app_take_opened_file") {
        const path = pending;
        pending = null;
        return Promise.resolve(path);
      }
      if (cmd === "project_get") return Promise.resolve(session);
      if (cmd === "project_open") {
        session = { ...makeState([], true), project_path: "/shoot/first.panobella.json" };
        return Promise.resolve(session);
      }
      if (cmd === "jobs_list" || cmd === "recipes_list_builtin") return Promise.resolve([]);
      return Promise.reject(new Error(`unexpected command ${cmd}`));
    });
    const opens = () => invokeMock.mock.calls.filter(([cmd]) => cmd === "project_open");

    renderApp();
    await waitFor(() => expect(opens()).toHaveLength(1));
    expect(opens()[0][1]).toEqual({
      path: "/shoot/first.panobella.json",
      keep_autosave: true,
    });
    await waitFor(() => expect(document.title).toContain("first.panobella.json"));

    pending = "/shoot/second.aurastitch.json";
    const { listen } = await import("@tauri-apps/api/event");
    const poke = vi.mocked(listen).mock.calls.find(([name]) => name === "panobella://open-file");
    (poke![1] as () => void)();
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    expect(opens()).toHaveLength(1);
  });
});
