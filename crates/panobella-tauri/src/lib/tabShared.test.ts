import { describe, expect, it } from "vite-plus/test";
import { fileName, projectionUiValue } from "./tabShared";

describe("tabShared", () => {
  it("extracts filename from unix and windows paths", () => {
    expect(fileName("/tmp/output/project.json")).toBe("project.json");
    expect(fileName("C:\\tmp\\output\\project.json")).toBe("project.json");
  });

  it("normalizes projection aliases to ui key", () => {
    expect(projectionUiValue("Spherical")).toBe("equirectangular");
    expect(projectionUiValue("transverse mercator")).toBe("transverse-mercator");
    expect(projectionUiValue("stereographic_down")).toBe("stereographic-down");
  });
});
