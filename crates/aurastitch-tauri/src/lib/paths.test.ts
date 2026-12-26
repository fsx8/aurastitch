/**
 * Review smalls 4a: the shared display-basename helper must handle both
 * POSIX and Windows separators — a `split("/")` alone renders full Windows
 * paths (`C:\dir\img.png` has no POSIX separator).
 */

import { describe, expect, it } from "vite-plus/test";
import { pathBaseName } from "./paths";

describe("pathBaseName (review smalls 4a)", () => {
  it("strips POSIX directories", () => {
    expect(pathBaseName("/abs/dir/boat.png")).toBe("boat.png");
  });

  it("strips Windows directories", () => {
    expect(pathBaseName("C:\\Users\\me\\Photos\\boat.png")).toBe("boat.png");
  });

  it("handles mixed separators", () => {
    expect(pathBaseName("C:\\Users/me\\boat.png")).toBe("boat.png");
  });

  it("passes bare file names through", () => {
    expect(pathBaseName("boat.png")).toBe("boat.png");
  });

  it("returns an empty string for an empty path", () => {
    expect(pathBaseName("")).toBe("");
  });
});
