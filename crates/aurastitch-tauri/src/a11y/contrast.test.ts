import { describe, expect, it } from "vite-plus/test";
import {
  PT_CHECKER_DARK,
  PT_CHECKER_LIGHT,
  PT_FIELD_BORDER_DARK,
  PT_FIELD_BORDER_LIGHT,
  PT_THEMES,
} from "../workbench/tokens";
import { contrastRatio } from "./contrast";

// The daisyUI themes in src/styles.css take their primary color from
// --pt-active-mark and put this text on it.
const ON_PRIMARY = { dark: "#1f1f1f", light: "#fafafa" };

// Mirrors src/workbench/theme.css through src/workbench/tokens.ts, for every
// accent in both themes. The rules are noted in theme.css and are never
// weakened here.

const DARK = PT_THEMES["dark blue"];
const LIGHT = PT_THEMES["light blue"];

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
      // Menu rows under the pointer, primary buttons, the active tool.
      expect(contrastRatio(tokens.onAccent, tokens.selection)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(tokens.onAccent, tokens.accentActiveIcon)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(tokens.link, tokens.selectionSoft)).toBeGreaterThanOrEqual(4.5);
    }
    for (const [name, tokens] of Object.entries(PT_THEMES)) {
      const text = name.startsWith("dark") ? ON_PRIMARY.dark : ON_PRIMARY.light;
      expect(contrastRatio(text, tokens.activeMark), name).toBeGreaterThanOrEqual(4.5);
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
      expect(
        contrastRatio(tokens.warn, tokens.bgWindow),
        `warn (${themeName})`,
      ).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("keeps inset field borders visible against their fill and window", () => {
    expect(contrastRatio(PT_FIELD_BORDER_DARK, DARK.bgField)).toBeGreaterThanOrEqual(1.15);
    expect(contrastRatio(PT_FIELD_BORDER_DARK, DARK.bgWindow)).toBeGreaterThanOrEqual(1.15);
    expect(contrastRatio(PT_FIELD_BORDER_LIGHT, LIGHT.bgField)).toBeGreaterThanOrEqual(1.15);
    expect(contrastRatio(PT_FIELD_BORDER_LIGHT, LIGHT.bgWindow)).toBeGreaterThanOrEqual(1.15);
    // The checkerboard stays decorative; only sanity-check that its two
    // squares differ so the canvas never renders as a flat field.
    expect(PT_CHECKER_DARK.a).not.toEqual(PT_CHECKER_DARK.b);
    expect(PT_CHECKER_LIGHT.a).not.toEqual(PT_CHECKER_LIGHT.b);
  });
});

describe("Picture window contrast", () => {
  for (const [name, t] of Object.entries(PT_THEMES)) {
    it(`reads well in ${name}`, () => {
      expect(contrastRatio(t.pictureSegmentFg, t.pictureSegment)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(t.fg, t.pictureSegmentOn)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(t.fgDim, t.pictureDrop)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(t.fg, t.pictureDrop)).toBeGreaterThanOrEqual(4.5);
      expect(contrastRatio(t.onAccent, t.picturePrimaryHover)).toBeGreaterThanOrEqual(4.5);
      // The ring around a chosen photo, against the strip.
      expect(contrastRatio(t.pictureMark, t.bgSidebar)).toBeGreaterThanOrEqual(3);
      expect(contrastRatio(t.pictureMark, t.bgWindow)).toBeGreaterThanOrEqual(3);
    });
  }
});
