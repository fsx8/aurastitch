import React from "react";

export type LocaleCode = string;

export type LocaleFileV1 = {
  version: 1;
  locale: string;
  strings: Record<string, string>;
};

const localeModules = import.meta.glob<{ default: LocaleFileV1 }>("./locales/*.json", {
  eager: true,
});

const LOCALE_FILES = Object.fromEntries(
  Object.values(localeModules).map((mod) => {
    const file = (mod as { default?: LocaleFileV1 }).default ?? (mod as unknown as LocaleFileV1);
    return [file.locale, file];
  }),
) as Record<string, LocaleFileV1>;

const DEFAULT_LOCALE: LocaleCode = "en";

const LOCALE_LABELS: Record<string, string> = {
  en: "English",
  es: "Español",
  fr: "Français",
};

export const SUPPORTED_LOCALES: { code: LocaleCode; label: string }[] = [
  ...Object.keys(LOCALE_FILES)
    .sort((a, b) => {
      if (a === DEFAULT_LOCALE) return -1;
      if (b === DEFAULT_LOCALE) return 1;
      return a.localeCompare(b);
    })
    .map((code) => ({ code, label: LOCALE_LABELS[code] ?? code })),
  { code: "pseudo", label: "Pseudo-Locale" },
];

export function normalizeLocale(input: unknown): LocaleCode {
  if (typeof input === "string" && (input === "pseudo" || input in LOCALE_FILES)) return input;
  return DEFAULT_LOCALE;
}

function isDevBuild(): boolean {
  try {
    // Vite injects import.meta.env at build time.
    const meta = import.meta as ImportMeta & {
      env?: {
        DEV?: boolean;
        PROD?: boolean;
      };
    };
    if (meta.env?.DEV === true) return true;
    if (meta.env?.PROD === true) return false;
  } catch {
    // ignore
  }
  // In tests, process.env is available; in the browser it may not exist.
  const runtimeProcess =
    typeof process !== "undefined" ? (process as { env?: { NODE_ENV?: string } }) : null;
  return runtimeProcess?.env?.NODE_ENV !== "production";
}

function pseudoize(input: string): string {
  // ASCII-only pseudo-locale: lengthen + bracket.
  const doubled = input
    .split(/(\{[a-zA-Z0-9_]+\})/g)
    .map((segment) => {
      if (/^\{[a-zA-Z0-9_]+\}$/.test(segment)) {
        return segment;
      }

      return segment
        .replace(/a/g, "aa")
        .replace(/e/g, "ee")
        .replace(/i/g, "ii")
        .replace(/o/g, "oo")
        .replace(/u/g, "uu")
        .replace(/A/g, "AA")
        .replace(/E/g, "EE")
        .replace(/I/g, "II")
        .replace(/O/g, "OO")
        .replace(/U/g, "UU");
    })
    .join("");
  return `[[ ${doubled} ]]`;
}

function interpolate(
  template: string,
  vars?: Record<string, string | number | boolean | null | undefined>,
): string {
  if (!vars) return template;
  return template.replace(/\{([a-zA-Z0-9_]+)\}/g, (_, name) => {
    const v = vars[name];
    if (v === null || v === undefined) return "";
    return String(v);
  });
}

export function translate(
  locale: LocaleCode,
  key: string,
  vars?: Record<string, string | number | boolean | null | undefined>,
): string {
  const base = LOCALE_FILES[DEFAULT_LOCALE]?.strings[key] ?? key;

  if (locale === "pseudo") {
    return interpolate(pseudoize(base), vars);
  }

  if (locale === "en") {
    return interpolate(base, vars);
  }

  const file = LOCALE_FILES[locale];
  const value = file?.strings?.[key];
  if (typeof value === "string") {
    return interpolate(value, vars);
  }

  const fallback = interpolate(base, vars);
  if (isDevBuild()) {
    return `[missing:${locale}] ${fallback}`;
  }
  return fallback;
}

// Marker helper for extraction tooling (no runtime effect).
export function k(key: string): string {
  return key;
}

export type I18nVars = Record<string, string | number | boolean | null | undefined>;
export type TranslateFn = (key: string, vars?: I18nVars) => string;

type I18nContextValue = {
  locale: LocaleCode;
  setLocale: (locale: LocaleCode) => void;
  tr: TranslateFn;
};

const I18nContext = React.createContext<I18nContextValue | null>(null);

export function I18nProvider(props: { children: React.ReactNode }) {
  const [locale, setLocale] = React.useState<LocaleCode>(DEFAULT_LOCALE);

  React.useEffect(() => {
    try {
      document.documentElement.lang = locale === "pseudo" ? DEFAULT_LOCALE : locale;
      document.documentElement.dir = "ltr";
    } catch {
      // ignore
    }
  }, [locale]);

  const tr = React.useCallback(
    (key: string, vars?: Record<string, string | number | boolean | null | undefined>) =>
      translate(locale, key, vars),
    [locale],
  );

  const value = React.useMemo(() => ({ locale, setLocale, tr }), [locale, tr]);
  return <I18nContext.Provider value={value}>{props.children}</I18nContext.Provider>;
}

export function useI18n(): I18nContextValue {
  const ctx = React.useContext(I18nContext);
  if (!ctx) {
    throw new Error("useI18n must be used within I18nProvider");
  }
  return ctx;
}

export function useTr() {
  return useI18n().tr;
}
