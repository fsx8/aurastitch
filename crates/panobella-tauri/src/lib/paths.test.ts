/**
 * Review smalls 4a: the shared display-basename helper must handle both
 * POSIX and Windows separators — a `split("/")` alone renders full Windows
 * paths (`C:\dir\img.png` has no POSIX separator).
 */

import { describe, expect, it } from "vite-plus/test";
import { besideFile, projectName, pathBaseName } from "./paths";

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

describe("project files", () => {
  it("names a project without any of its endings", () => {
    for (const ending of [
      ".panobella",
      ".panobella.json",
      ".aurastitch.json",
      ".aurastitch",
      ".json",
    ])
      expect(projectName(`/a/Quiet coast${ending}`)).toBe("Quiet coast");
  });

  it("puts another file beside a project, whatever its name", () => {
    expect(besideFile("/a/boat.panobella", "rig.json")).toBe("/a/rig.json");
    expect(besideFile("/boat.panobella", "rig.json")).toBe("/rig.json");
    expect(besideFile("C:\\a\\boat.json", "rig.json")).toBe("C:\\a\\rig.json");
  });
});
