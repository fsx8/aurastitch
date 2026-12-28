import { describe, expect, it } from "vite-plus/test";
import { errorMessage, profileDisplayName } from "./actionsShared";

describe("lens profile action helpers", () => {
  it("prefers the explicit profile name for display", () => {
    expect(profileDisplayName({ id: "profile-a", name: "Alpha" } as any)).toBe("Alpha");
    expect(profileDisplayName({ id: "profile-b" } as any)).toBe("profile-b");
    expect(profileDisplayName(null)).toBe("");
  });

  it("normalizes thrown values into strings", () => {
    expect(errorMessage(new Error("boom"))).toBe("boom");
    expect(errorMessage("fallback")).toBe("fallback");
  });
});
