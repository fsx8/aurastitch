import { render, screen, waitFor } from "@testing-library/react";
import React from "react";
import { describe, expect, it, beforeEach, afterEach, vi } from "vite-plus/test";
import { appSetWindowTheme } from "./runtime";
import { applyStartTheme, resolveAppThemePreference, useAppTheme } from "./theme";

vi.mock("./runtime", () => ({ appSetWindowTheme: vi.fn() }));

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

function ThemeProbe(props: { preferred?: "light" | "dark" | "system" | null; known?: boolean }) {
  const { theme, preference } = useAppTheme(props.preferred, props.known);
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
    localStorage.setItem("panobella.theme", "light");
    expect(resolveAppThemePreference("system")).toBe("system");
    expect(resolveAppThemePreference("dark")).toBe("dark");
  });

  it("still reads the theme stored under the old name, the new key winning", () => {
    localStorage.setItem("aurastitch.theme", "dark");
    expect(resolveAppThemePreference(null)).toBe("dark");
    localStorage.setItem("panobella.theme", "light");
    expect(resolveAppThemePreference(null)).toBe("light");
  });

  it("falls back to the stored value, then the system", () => {
    localStorage.setItem("panobella.theme", "light");
    expect(resolveAppThemePreference(null)).toBe("light");
    localStorage.removeItem("panobella.theme");
    expect(resolveAppThemePreference(null)).toBe("system");
  });

  it("ignores invalid stored values", () => {
    localStorage.setItem("panobella.theme", "sepia");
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

  it("has the window follow each change of the choice, once it is read", () => {
    installMatchMedia(false);
    const set = vi.mocked(appSetWindowTheme);
    set.mockClear();
    const view = render(<ThemeProbe />);
    expect(set).not.toHaveBeenCalled();
    for (const preferred of ["dark", "light", "system"] as const) {
      view.rerender(<ThemeProbe preferred={preferred} known />);
    }
    // `null` hands the window back to the system.
    expect(set.mock.calls).toEqual([["dark"], ["light"], [null]]);
  });

  it("themes the page before the first render", () => {
    installMatchMedia(true);
    applyStartTheme();
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    localStorage.setItem("panobella.theme", "light");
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
