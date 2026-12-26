import { describe, expect, it } from "vite-plus/test";
import {
  PT_CHECKER_DARK,
  PT_CHECKER_LIGHT,
  PT_FIELD_BORDER_DARK,
  PT_FIELD_BORDER_LIGHT,
  PT_TOKENS_DARK,
  PT_TOKENS_LIGHT,
  type PtThemeTokens,
} from "../workbench/tokens";
import { contrastRatio } from "./contrast";

// Keep these in sync with the custom daisyUI theme blocks in src/styles.css
// (tokens: base-100, base-content, primary, primary-content per theme).
const THEMES = {
  light: {
    base100: "#fafafa",
    baseContent: "#1f1f1f",
    primary: "#7438bf",
    primaryContent: "#ffffff",
  },
  dark: {
    base100: "#232323",
    baseContent: "#ececec",
    primary: "#b592f2",
    primaryContent: "#1a1424",
  },
} as const;

// Token fixtures. Mirrors src/workbench/theme.css via
// src/workbench/tokens.ts. The contrast rules are noted in theme.css and
// asserted here at their adjusted values — never weakened.
const PT_THEMES: Record<string, PtThemeTokens> = {
  dark: PT_TOKENS_DARK,
  light: PT_TOKENS_LIGHT,
};

const WHITE = "#ffffff";

describe("a11y contrast baselines", () => {
  it("meets WCAG AA contrast for key foreground/background pairs in both themes", () => {
    for (const colors of Object.values(THEMES)) {
      // Normal text: >= 4.5:1
      expect(contrastRatio(colors.baseContent, colors.base100)).toBeGreaterThanOrEqual(4.5);

      expect(contrastRatio(colors.primaryContent, colors.primary)).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("keeps focus ring visible against primary page surfaces in both themes", () => {
    // Non-text focus indicators: >= 3:1 is a reasonable baseline.
    for (const colors of Object.values(THEMES)) {
      expect(contrastRatio(colors.primary, colors.base100)).toBeGreaterThanOrEqual(3.0);
    }
  });
});

describe("token contrast", () => {
  // Every text role x surface pair the shell actually renders.
  const TEXT_SURFACES = [
    "bgWindow",
    "bgToolbar",
    "bgSidebar",
    "bgPanelHeader",
    "bgPanel",
    "bgField",
    "canvasBg",
  ] as const;
  // --pt-fg-dim is used on window/toolbar/sidebar/menu/field/canvas surfaces;
  // panel-header captions render --pt-fg.
  const DIM_SURFACES = [
    "bgWindow",
    "bgToolbar",
    "bgSidebar",
    "bgPanel",
    "bgField",
    "canvasBg",
  ] as const;
  // Links render inside panel/window bodies, never on the sidebar or header band.
  const LINK_SURFACES = ["bgWindow", "bgSidebar", "canvasBg"] as const;

  it("meets AA (4.5:1) for every text role x surface pair", () => {
    for (const [themeName, tokens] of Object.entries(PT_THEMES)) {
      for (const surface of TEXT_SURFACES) {
        expect(
          contrastRatio(tokens.fg, tokens[surface]),
          `fg on ${surface} (${themeName})`,
        ).toBeGreaterThanOrEqual(4.5);
      }
      for (const surface of DIM_SURFACES) {
        expect(
          contrastRatio(tokens.fgDim, tokens[surface]),
          `fgDim on ${surface} (${themeName})`,
        ).toBeGreaterThanOrEqual(4.5);
      }
      for (const surface of LINK_SURFACES) {
        expect(
          contrastRatio(tokens.link, tokens[surface]),
          `link on ${surface} (${themeName})`,
        ).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("meets AA for text rendered on selection/accent fills", () => {
    for (const tokens of Object.values(PT_THEMES)) {
      // Selected sidebar rows / menu rows: white label on the selection fill.
      expect(contrastRatio(WHITE, tokens.selection)).toBeGreaterThanOrEqual(4.5);
      // Primary buttons and the active-tool pill: white on the accent fill.
      expect(contrastRatio(WHITE, tokens.accentActiveIcon)).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("keeps focus ring >= 3:1 on every surface it is drawn over", () => {
    for (const [themeName, tokens] of Object.entries(PT_THEMES)) {
      for (const surface of TEXT_SURFACES) {
        expect(
          contrastRatio(tokens.focusRing, tokens[surface]),
          `focusRing on ${surface} (${themeName})`,
        ).toBeGreaterThanOrEqual(3.0);
      }
    }
  });

  it("keeps the active mark and text readable on the tint of selected items", () => {
    for (const [themeName, tokens] of Object.entries(PT_THEMES)) {
      // Selected rows, the active sidebar tile and active tool buttons.
      expect(
        contrastRatio(tokens.fg, tokens.selectionSoft),
        `fg (${themeName})`,
      ).toBeGreaterThanOrEqual(4.5);
      // The active icon is a non-text indicator (WCAG 1.4.11).
      expect(
        contrastRatio(tokens.activeMark, tokens.selectionSoft),
        `mark (${themeName})`,
      ).toBeGreaterThanOrEqual(3.0);
      // Step numbers and section headings are text on the window.
      expect(
        contrastRatio(tokens.activeMark, tokens.bgWindow),
        `heading (${themeName})`,
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        contrastRatio(tokens.activeMark, tokens.bgSidebar),
        `editor heading (${themeName})`,
      ).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("keeps error text and the on state readable", () => {
    for (const [themeName, tokens] of Object.entries(PT_THEMES)) {
      expect(
        contrastRatio(tokens.danger, tokens.bgWindow),
        `danger (${themeName})`,
      ).toBeGreaterThanOrEqual(4.5);
      expect(
        contrastRatio(tokens.ok, tokens.bgSidebar),
        `ok (${themeName})`,
      ).toBeGreaterThanOrEqual(3.0);
    }
  });

  it("keeps inset field borders visible against their fill and window", () => {
    expect(contrastRatio(PT_FIELD_BORDER_DARK, PT_TOKENS_DARK.bgField)).toBeGreaterThanOrEqual(
      1.15,
    );
    expect(contrastRatio(PT_FIELD_BORDER_DARK, PT_TOKENS_DARK.bgWindow)).toBeGreaterThanOrEqual(
      1.15,
    );
    expect(contrastRatio(PT_FIELD_BORDER_LIGHT, PT_TOKENS_LIGHT.bgField)).toBeGreaterThanOrEqual(
      1.15,
    );
    expect(contrastRatio(PT_FIELD_BORDER_LIGHT, PT_TOKENS_LIGHT.bgWindow)).toBeGreaterThanOrEqual(
      1.15,
    );
    // The checkerboard stays decorative; only sanity-check that its two
    // squares differ so the canvas never renders as a flat field.
    expect(PT_CHECKER_DARK.a).not.toEqual(PT_CHECKER_DARK.b);
    expect(PT_CHECKER_LIGHT.a).not.toEqual(PT_CHECKER_LIGHT.b);
  });
});
