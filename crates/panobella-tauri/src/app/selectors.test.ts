import { describe, expect, it } from "vite-plus/test";
import { selectUiMode } from "./selectors";

describe("app selectors", () => {
  it("prefers draft ui mode when present", () => {
    const mode = selectUiMode({
      prefsDraft: { ui_mode: "advanced" } as any,
      projectState: { preferences: { ui_mode: "simple" } } as any,
    });
    expect(mode).toBe("advanced");
  });

  it("falls back to persisted project preference", () => {
    const mode = selectUiMode({
      prefsDraft: null,
      projectState: { preferences: { ui_mode: "advanced" } } as any,
    });
    expect(mode).toBe("advanced");
  });

  it("defaults to simple when no preference exists", () => {
    const mode = selectUiMode({
      prefsDraft: null,
      projectState: null,
    });
    expect(mode).toBe("simple");
  });
});
