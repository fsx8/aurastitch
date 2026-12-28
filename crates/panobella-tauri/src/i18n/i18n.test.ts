import { describe, expect, it } from "vite-plus/test";

import { translate } from "./index";

describe("i18n translate", () => {
  it("interpolates variables", () => {
    expect(translate("en", "Hello {name}", { name: "Sam" })).toBe("Hello Sam");
  });

  it("falls back to key when missing from en", () => {
    expect(translate("en", "Unknown key")).toBe("Unknown key");
  });

  it("adds a visible marker in dev for missing locale keys", () => {
    const out = translate("es", "Definitely missing in es");
    expect(out.includes("[missing:es]")).toBe(true);
  });

  it("pseudo-locale expands strings", () => {
    const out = translate("pseudo", "Preferences");
    expect(out.startsWith("[[")).toBe(true);
    expect(out.endsWith("]]")).toBe(true);
  });
});
