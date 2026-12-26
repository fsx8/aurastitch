import { describe, expect, it } from "vite-plus/test";
import { HELP_REGISTRY, TAB_HELP_ID } from "./registry";

describe("help registry", () => {
  it("has help targets for every workflow tab", () => {
    const tabs = Object.keys(TAB_HELP_ID);
    expect(tabs).toContain("project_assistant");
    expect(tabs).toContain("source_images");
    expect(tabs).toContain("control_points");
    expect(tabs).toContain("image_parameters");
    expect(tabs).toContain("exposure");
    expect(tabs).toContain("lens_settings");
    expect(tabs).toContain("preview");
    expect(tabs).toContain("create_panorama");
  });

  it("uses docs/ paths for all targets", () => {
    for (const [id, t] of Object.entries(HELP_REGISTRY)) {
      expect(t.docPath.startsWith("docs/")).toBe(true);
      expect(t.docPath.endsWith(".md") || t.docPath.endsWith(".json")).toBe(true);
      // Make it hard to accidentally point at unversioned content.
      expect(
        t.docPath.startsWith("docs/cookbook/") || t.docPath.startsWith("docs/compatibility/"),
      ).toBe(true);
      if (t.anchor != null) {
        expect(t.anchor.length).toBeGreaterThan(0);
        expect(t.anchor.includes(" ")).toBe(false);
      }
      // IDs are stable, URL-ish tokens.
      expect(id.includes(" ")).toBe(false);
    }
  });
});
