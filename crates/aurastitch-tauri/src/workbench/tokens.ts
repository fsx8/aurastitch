/**
 * Hex mirror of the token layer (`src/workbench/theme.css`).
 *
 * The contrast fixtures (`src/a11y/contrast.test.ts`) assert against these
 * values; keep the two files in sync — every change here is a theme.css
 * change too, and vice versa. The contrast rules are noted in theme.css.
 */

export type PtThemeTokens = {
  bgWindow: string;
  bgSidebar: string;
  bgPanelHeader: string;
  bgPanel: string;
  bgField: string;
  bgToolbar: string;
  fg: string;
  fgDim: string;
  accentActiveIcon: string;
  selection: string;
  selectionSoft: string;
  focusRing: string;
  activeMark: string;
  link: string;
  danger: string;
  ok: string;
  canvasBg: string;
};

/** Dark is the default theme. */
export const PT_TOKENS_DARK: PtThemeTokens = {
  bgWindow: "#232323",
  bgSidebar: "#191919",
  bgPanelHeader: "#232323",
  bgPanel: "#2b2b2b",
  bgField: "#303030",
  bgToolbar: "#191919",
  fg: "#ececec",
  fgDim: "#a8a8a8",
  accentActiveIcon: "#7f45cc",
  selection: "#7f45cc",
  selectionSoft: "#453463",
  focusRing: "#b592f2",
  activeMark: "#c3a4f7",
  link: "#c3a4f7",
  danger: "#f08a86",
  ok: "#5cc9a7",
  canvasBg: "#161616",
};

export const PT_TOKENS_LIGHT: PtThemeTokens = {
  bgWindow: "#fafafa",
  bgSidebar: "#ededed",
  bgPanelHeader: "#fafafa",
  bgPanel: "#ffffff",
  bgField: "#ffffff",
  bgToolbar: "#ededed",
  fg: "#1f1f1f",
  fgDim: "#5b5b5b",
  accentActiveIcon: "#7438bf",
  selection: "#7438bf",
  selectionSoft: "#e2d5f6",
  focusRing: "#7f45cc",
  activeMark: "#7438bf",
  link: "#6a30b3",
  danger: "#b3261e",
  ok: "#1c7f63",
  canvasBg: "#e4e4e4",
};

export const PT_FIELD_BORDER_DARK = "#494949";
export const PT_FIELD_BORDER_LIGHT = "#c3c3c3";
export const PT_CHECKER_DARK = { a: "#1b1b1b", b: "#242424" };
export const PT_CHECKER_LIGHT = { a: "#dadada", b: "#cecece" };
