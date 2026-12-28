import { describe, expect, it } from "vite-plus/test";
import { translate, type TranslateFn } from "../i18n";
import { BACKEND_TEXTS, backendErrorText } from "./jobTexts";

const translator =
  (locale: string): TranslateFn =>
  (key, vars) =>
    translate(locale, key, vars);

describe("texts of the backend", () => {
  it("translates errors and drops their code", () => {
    for (const text of BACKEND_TEXTS) {
      expect(backendErrorText(`AS-ALIGN-DISCONNECTED: ${text}`, translator("en"))).toBe(text);
      for (const locale of ["es", "fr"]) {
        expect(backendErrorText(text, translator(locale))).not.toBe(text);
      }
    }
  });
});
