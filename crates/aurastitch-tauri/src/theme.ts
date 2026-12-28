import React from "react";
import type { AccentPref } from "./app/types/preferences";
import { appSetWindowTheme } from "./runtime";

export type AppTheme = "light" | "dark";
export type AppThemePreference = AppTheme | "system";

const STORAGE_KEY = "aurastitch.theme";

function preferredTheme(): AppTheme {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return "light";
  }
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function readStoredThemePreference(): AppThemePreference | null {
  try {
    const stored = localStorage.getItem(STORAGE_KEY);
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
    // ignore storage failures
  }
  return null;
}

const TRANSITION_SUPPRESS_CLASS = "as-theme-switching";

function applyTheme(theme: AppTheme) {
  const root = document.documentElement;
  // A theme flip must repaint instantly: muted-color transitions otherwise
  // leave topbar/menu chrome readable in the previous theme's colors for a
  // moment after switching. Keep the suppression synchronous — disable the
  // transitions, flip the theme, flush style once, then re-enable.
  root.classList.add(TRANSITION_SUPPRESS_CLASS);
  root.setAttribute("data-theme", theme);
  void root.getBoundingClientRect();
  root.classList.remove(TRANSITION_SUPPRESS_CLASS);
}

/**
 * Theme resolution: the persisted `PreferencesV1.theme` wins, then
 * the pre-preference localStorage value, then "system", which follows the
 * OS scheme.
 */
export function resolveAppThemePreference(
  preferred: AppThemePreference | null | undefined,
): AppThemePreference {
  if (preferred === "light" || preferred === "dark" || preferred === "system") {
    return preferred;
  }
  return readStoredThemePreference() ?? "system";
}

/** Themes the page before the first render, while the preferences are not read
 * yet. In the app the window already has the chosen theme then, so the system
 * scheme of the page is the right answer. */
export function applyStartTheme(): void {
  applyAccent(storedAccent());
  const preference = resolveAppThemePreference(null);
  applyTheme(preference === "system" ? preferredTheme() : preference);
}

const ACCENT_KEY = "aurastitch.accent";

/** The accent of the last start, for the time before the preferences are read. */
function storedAccent(): AccentPref {
  try {
    const stored = localStorage.getItem(ACCENT_KEY);
    if (stored === "pink" || stored === "orange") return stored;
  } catch {
    // ignore storage failures
  }
  return "blue";
}

function applyAccent(accent: AccentPref) {
  document.documentElement.setAttribute("data-accent", accent);
}

/** `known`: the preferences are read. */
export function useAppAccent(preferred: AccentPref | null, known: boolean) {
  React.useEffect(() => {
    if (!known) return;
    const accent = preferred ?? "blue";
    applyAccent(accent);
    try {
      localStorage.setItem(ACCENT_KEY, accent);
    } catch {
      // ignore storage failures
    }
  }, [preferred, known]);
}

/** `known`: the preferences are read, so the native window (title bar, menus)
 * can follow the choice as well. */
export function useAppTheme(preferred?: AppThemePreference | null, known = false) {
  const [systemTheme, setSystemTheme] = React.useState<AppTheme>(() => preferredTheme());
  const preference = resolveAppThemePreference(preferred);
  const theme = preference === "system" ? systemTheme : preference;

  React.useEffect(() => {
    applyTheme(theme);
  }, [theme]);

  React.useEffect(() => {
    if (known) appSetWindowTheme(preference === "system" ? null : preference);
  }, [known, preference]);

  React.useEffect(() => {
    const media = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!media) {
      return;
    }
    const onChange = () => {
      setSystemTheme(media.matches ? "dark" : "light");
    };
    media.addEventListener?.("change", onChange);
    return () => media.removeEventListener?.("change", onChange);
  }, []);

  return {
    theme,
    preference,
  };
}
