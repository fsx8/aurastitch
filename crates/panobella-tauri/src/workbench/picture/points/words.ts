/** A distance with one digit after the point, in the language of the user. */
export function pixels(value: number, locale: string): string {
  return value.toLocaleString(locale === "pseudo" ? "en" : locale, {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  });
}

/** A limit: whole numbers stay whole. */
export function pixelLimit(value: number, locale: string): string {
  return value.toLocaleString(locale === "pseudo" ? "en" : locale, { maximumFractionDigits: 1 });
}
