/**
 * Hex mirror of the token layer (`src/workbench/theme.css`).
 *
 * The contrast fixtures (`src/a11y/contrast.test.ts`) assert against these
 * values; keep the two files in sync — every change here is a theme.css
 * change too, and vice versa. The contrast rules are noted in theme.css.
 */

export type PtSurfaceTokens = {
  bgWindow: string;
  bgSidebar: string;
  bgPanelHeader: string;
  bgPanel: string;
  bgField: string;
  bgToolbar: string;
  fg: string;
  fgDim: string;
  danger: string;
  ok: string;
  warn: string;
  canvasBg: string;
  /** Picture window. */
  pictureSegment: string;
  pictureSegmentOn: string;
  pictureSegmentFg: string;
  pictureDrop: string;
};

export type PtAccentTokens = {
  accentActiveIcon: string;
  selection: string;
  onAccent: string;
  selectionSoft: string;
  focusRing: string;
  activeMark: string;
  link: string;
  pictureMark: string;
  picturePrimaryHover: string;
};

export type PtThemeTokens = PtSurfaceTokens & PtAccentTokens;

const SURFACES_DARK: PtSurfaceTokens = {
  bgWindow: "#232323",
  bgSidebar: "#191919",
  bgPanelHeader: "#232323",
  bgPanel: "#2b2b2b",
  bgField: "#303030",
  bgToolbar: "#191919",
  fg: "#ececec",
  fgDim: "#a8a8a8",
  danger: "#f08a86",
  ok: "#5cc9a7",
  warn: "#e5b04a",
  canvasBg: "#161616",
  pictureSegment: "#121212",
  pictureSegmentOn: "#434343",
  pictureSegmentFg: "#c9c9c9",
  pictureDrop: "#1c1c1c",
};

const SURFACES_LIGHT: PtSurfaceTokens = {
  bgWindow: "#fafafa",
  bgSidebar: "#ededed",
  bgPanelHeader: "#fafafa",
  bgPanel: "#ffffff",
  bgField: "#ffffff",
  bgToolbar: "#ededed",
  fg: "#1f1f1f",
  fgDim: "#5b5b5b",
  danger: "#b3261e",
  ok: "#1c7f63",
  warn: "#96690c",
  canvasBg: "#e4e4e4",
  pictureSegment: "#dcdcdc",
  pictureSegmentOn: "#ffffff",
  pictureSegmentFg: "#3d3d3d",
  pictureDrop: "#eeeeee",
};

/** The accents, with the status color that one of them moves. */
export const PT_ACCENTS: Record<
  "blue" | "pink" | "orange",
  Record<"dark" | "light", PtAccentTokens & Partial<PtSurfaceTokens>>
> = {
  blue: {
    dark: {
      accentActiveIcon: "#1a75a9",
      selection: "#1a75a9",
      onAccent: "#ffffff",
      selectionSoft: "#1d3b4e",
      focusRing: "#4fb0e3",
      activeMark: "#7cc4ec",
      link: "#7cc4ec",
      pictureMark: "#2390cc",
      picturePrimaryHover: "#1f7cb1",
    },
    light: {
      accentActiveIcon: "#1a75a9",
      selection: "#1a75a9",
      onAccent: "#ffffff",
      selectionSoft: "#cde6f4",
      focusRing: "#1a75a9",
      activeMark: "#0f5d8a",
      link: "#0f5d8a",
      pictureMark: "#1c7fb6",
      picturePrimaryHover: "#135f8b",
    },
  },
  pink: {
    dark: {
      accentActiveIcon: "#c93865",
      selection: "#c93865",
      onAccent: "#ffffff",
      selectionSoft: "#52293a",
      focusRing: "#ee7d9c",
      activeMark: "#f5a0b8",
      link: "#f5a0b8",
      pictureMark: "#e5557f",
      picturePrimaryHover: "#d03f6c",
      danger: "#ff7f57",
    },
    light: {
      accentActiveIcon: "#c42e5d",
      selection: "#c42e5d",
      onAccent: "#ffffff",
      selectionSoft: "#fadbe4",
      focusRing: "#c42e5d",
      activeMark: "#a5234c",
      link: "#a5234c",
      pictureMark: "#d63f6d",
      picturePrimaryHover: "#a5234c",
      danger: "#ad3a00",
    },
  },
  orange: {
    dark: {
      accentActiveIcon: "#f99656",
      selection: "#f99656",
      onAccent: "#241204",
      selectionSoft: "#523522",
      focusRing: "#f99656",
      activeMark: "#fbb083",
      link: "#fbb083",
      pictureMark: "#f99656",
      picturePrimaryHover: "#ffa970",
      warn: "#ead94c",
    },
    light: {
      accentActiveIcon: "#f99656",
      selection: "#f99656",
      onAccent: "#241204",
      selectionSoft: "#fde1cf",
      focusRing: "#c25a12",
      activeMark: "#8f3f08",
      link: "#8f3f08",
      pictureMark: "#cf6217",
      picturePrimaryHover: "#f08440",
      warn: "#746600",
    },
  },
};

/** Every theme as it is on the screen, by theme and accent. */
export const PT_THEMES: Record<string, PtThemeTokens> = Object.fromEntries(
  Object.entries(PT_ACCENTS).flatMap(([accent, { dark, light }]) => [
    [`dark ${accent}`, { ...SURFACES_DARK, ...dark }],
    [`light ${accent}`, { ...SURFACES_LIGHT, ...light }],
  ]),
);

export const PT_FIELD_BORDER_DARK = "#494949";
export const PT_FIELD_BORDER_LIGHT = "#c3c3c3";
export const PT_CHECKER_DARK = { a: "#1b1b1b", b: "#242424" };
export const PT_CHECKER_LIGHT = { a: "#dadada", b: "#cecece" };
