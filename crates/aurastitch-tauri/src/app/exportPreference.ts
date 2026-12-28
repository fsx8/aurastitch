/** The export choice the user made last. It is kept in localStorage, for all
 * projects, and wins over the defaults. */

import type { AppStoreState } from "./store";

const KEY = "aurastitch.export-choice";

export type ExportChoice = Pick<
  AppStoreState,
  "exportFormat" | "exportFormatOptions" | "exportIndividualLayers"
>;

export const DEFAULT_EXPORT_CHOICE: ExportChoice = {
  exportFormat: "jpeg",
  exportFormatOptions: {
    jpegQuality: 95,
    jpegChroma: "444",
    tiffBitDepth: 8,
    tiffCompression: "zip",
    dither: "default",
  },
  exportIndividualLayers: false,
};

const FORMATS: ReadonlySet<string> = new Set([
  "png",
  "png16",
  "jpeg",
  "tiff",
  "exr",
  "jxl",
  "jxl16",
  "jp2",
  "psd",
  "psb",
]);

export function loadExportChoice(): ExportChoice {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "{}") as Partial<ExportChoice>;
    return {
      exportFormat: FORMATS.has(saved.exportFormat ?? "")
        ? saved.exportFormat!
        : DEFAULT_EXPORT_CHOICE.exportFormat,
      exportFormatOptions: {
        ...DEFAULT_EXPORT_CHOICE.exportFormatOptions,
        ...saved.exportFormatOptions,
      },
      exportIndividualLayers: saved.exportIndividualLayers === true,
    };
  } catch {
    return DEFAULT_EXPORT_CHOICE;
  }
}

export function saveExportChoice(change: Partial<ExportChoice>): void {
  try {
    localStorage.setItem(KEY, JSON.stringify({ ...loadExportChoice(), ...change }));
  } catch {
    // Without storage the choice lasts as long as the window.
  }
}

export function forgetExportChoice(): void {
  try {
    localStorage.removeItem(KEY);
  } catch {
    // Nothing was kept.
  }
}
