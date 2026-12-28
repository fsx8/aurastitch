import { render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, beforeEach, afterEach, vi } from "vite-plus/test";
import { applyStartTheme, resolveAppThemePreference, useAppTheme } from "./theme";

type MatchMediaController = {
  setMatches: (next: boolean) => void;
};

function installMatchMedia(initialMatches: boolean): MatchMediaController {
  let matches = initialMatches;
  const listeners = new Set<() => void>();

  vi.stubGlobal(
    "matchMedia",
    vi.fn().mockImplementation(() => ({
      get matches() {
        return matches;
      },
      media: "(prefers-color-scheme: dark)",
      onchange: null,
      addEventListener: (_event: string, listener: () => void) => listeners.add(listener),
      removeEventListener: (_event: string, listener: () => void) => listeners.delete(listener),
      addListener: (listener: () => void) => listeners.add(listener),
      removeListener: (listener: () => void) => listeners.delete(listener),
      dispatchEvent: () => true,
    })),
  );

  return {
    setMatches(next: boolean) {
      matches = next;
      for (const listener of listeners) {
        listener();
      }
    },
  };
}

function ThemeProbe(props: { preferred?: "light" | "dark" | "system" | null }) {
  const { theme, preference } = useAppTheme(props.preferred);
  return (
    <div>
      <div data-testid="theme">{theme}</div>
      <div data-testid="preference">{preference}</div>
    </div>
  );
}

describe("resolveAppThemePreference", () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it("follows the system when no preference and nothing stored", () => {
    expect(resolveAppThemePreference(null)).toBe("system");
    expect(resolveAppThemePreference(undefined)).toBe("system");
  });

  it("honors the persisted preference over storage", () => {
    localStorage.setItem("aurastitch.theme", "light");
    expect(resolveAppThemePreference("system")).toBe("system");
    expect(resolveAppThemePreference("dark")).toBe("dark");
  });

  it("falls back to the stored value, then the system", () => {
    localStorage.setItem("aurastitch.theme", "light");
    expect(resolveAppThemePreference(null)).toBe("light");
    localStorage.removeItem("aurastitch.theme");
    expect(resolveAppThemePreference(null)).toBe("system");
  });

  it("ignores invalid stored values", () => {
    localStorage.setItem("aurastitch.theme", "sepia");
    expect(resolveAppThemePreference(null)).toBe("system");
  });
});

describe("useAppTheme", () => {
  beforeEach(() => {
    localStorage.clear();
    document.documentElement.removeAttribute("data-theme");
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("follows the system without a choice, at once", async () => {
    const media = installMatchMedia(false);
    render(<ThemeProbe />);
    await waitFor(() => {
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });
    media.setMatches(true);
    await waitFor(() => {
      expect(screen.getByTestId("theme").textContent).toBe("dark");
      expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    });
  });

  it("themes the page before the first render", () => {
    installMatchMedia(true);
    applyStartTheme();
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    localStorage.setItem("aurastitch.theme", "light");
    applyStartTheme();
    expect(document.documentElement.getAttribute("data-theme")).toBe("light");
  });

  it("follows the persisted preference", async () => {
    installMatchMedia(false);
    render(<ThemeProbe preferred="light" />);

    await waitFor(() => {
      expect(screen.getByTestId("preference").textContent).toBe("light");
      expect(screen.getByTestId("theme").textContent).toBe("light");
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });
  });

  it("follows system scheme changes while preference is system", async () => {
    const media = installMatchMedia(false);
    render(<ThemeProbe preferred="system" />);

    await waitFor(() => {
      expect(screen.getByTestId("preference").textContent).toBe("system");
      expect(screen.getByTestId("theme").textContent).toBe("light");
      expect(document.documentElement.getAttribute("data-theme")).toBe("light");
    });

    media.setMatches(true);

    await waitFor(() => {
      expect(screen.getByTestId("preference").textContent).toBe("system");
      expect(screen.getByTestId("theme").textContent).toBe("dark");
      expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    });
  });
});
