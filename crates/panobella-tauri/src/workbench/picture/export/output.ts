/** What the Create panel and Export share about the file to write. */

import type { AppStoreState } from "../../../app/store";
import { k } from "../../../i18n";
import { pickSaveFile } from "../../../tauriDialogs";

export const LDR_COLORSPACE_OPTIONS = [
  // k() markers: rendered through tr(option.label) — see the format entries.
  { value: "srgb", label: k("sRGB IEC61966-2.1") },
  { value: "display_p3", label: k("Display P3") },
  { value: "rec2020", label: k("Rec. 2020") },
  { value: "aces_cg", label: k("ACEScg (AP1, linear)") },
  { value: "aces2065_1", label: k("ACES2065-1 (AP0, linear)") },
  { value: "linear", label: k("Linear (scene-referred)") },
];

type Format = AppStoreState["exportFormat"];

const FILTERS: Record<Format, { name: string; extensions: string[] }> = {
  png: { name: "PNG image", extensions: ["png"] },
  png16: { name: "PNG image (16-bit)", extensions: ["png"] },
  jpeg: { name: "JPEG image", extensions: ["jpg", "jpeg"] },
  tiff: { name: "TIFF image", extensions: ["tif", "tiff"] },
  exr: { name: "OpenEXR image", extensions: ["exr"] },
  jxl: { name: "JPEG XL image", extensions: ["jxl"] },
  jxl16: { name: "JPEG XL image (16-bit)", extensions: ["jxl"] },
  jp2: { name: "JPEG 2000 image", extensions: ["jp2"] },
  psd: { name: "Photoshop document", extensions: ["psd"] },
  psb: { name: "Photoshop large document", extensions: ["psb"] },
};

function extensionOf(format: Format) {
  const names: Partial<Record<Format, string>> = {
    jpeg: "jpg",
    tiff: "tif",
    png16: "png",
    jxl16: "jxl",
  };
  return names[format] ?? format;
}

/** The name the export writes: it gives the chosen file the format's ending. */
export function writtenName(name: string, format: Format) {
  return `${name.replace(/\.[^.]*$/, "")}.${extensionOf(format)}`;
}

/** Asks for the file to write; null when the dialog was closed. */
export function pickOutputFile(format: Format, title: string) {
  return pickSaveFile({
    title,
    defaultPath: `panorama.${extensionOf(format)}`,
    filters: [FILTERS[format]],
  });
}
