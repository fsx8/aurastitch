import { invoke } from "@tauri-apps/api/core";
import { describe, expect, it, vi } from "vite-plus/test";
import { openFilesOrType, saveFileOrType } from "./tauriDialogs";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

describe("choosers that can take a typed path", () => {
  it("asks for one only where there is no native dialog, not on cancel", async () => {
    const typed = vi.fn(async () => "/typed.json");

    vi.mocked(invoke).mockResolvedValueOnce([]).mockResolvedValueOnce(null);
    expect(await openFilesOrType({ title: "t" }, typed)).toBeNull();
    expect(await saveFileOrType({ title: "t" }, typed)).toBeNull();
    expect(typed).not.toHaveBeenCalled();

    vi.mocked(invoke).mockRejectedValue(new Error("no dialog"));
    expect(await openFilesOrType({ title: "t" }, typed)).toBe("/typed.json");
    expect(await saveFileOrType({ title: "t" }, typed)).toBe("/typed.json");
  });
});
