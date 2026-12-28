import { k, type TranslateFn } from "../i18n";

/** Plain texts the backend sends for the window; the locales hold them. */
export const BACKEND_TEXTS = [
  k(
    "These photos could not be aligned: no two of them share enough details. Use photos that overlap by about a third.",
  ),
  k(
    "These photos share details, but they do not fit together. Take all photos from the same spot, or set points by hand.",
  ),
  k("This project does not support the closer search. Set points by hand."),
  k("No area without empty edges was found."),
  k("Align the photos first."),
  k("The project changed in the meantime. Please try again."),
];

/** A failed job's message or a command's error, translated, without its code. */
export function backendErrorText(message: string, tr: TranslateFn): string {
  return tr(message.replace(/^AS-[A-Z0-9-]+: /, ""));
}
