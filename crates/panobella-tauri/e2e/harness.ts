import { expect, type Page } from "@playwright/test";

/**
 * Shared harness for the golden-flow specs.
 *
 * All specs drive the real browser shell against the `browser-mock` profile
 * (installed by src/main.tsx in Vite dev mode). The mock simulates the full
 * IPC surface with a synthetic 180-image project, so no Tauri backend is
 * needed. Assertions are role/text-based only; the shell's visual baseline
 * lives in e2e/__screenshots__/workbench/ (shell-screenshots.spec.ts).
 */

export const MOCK_URL = "http://127.0.0.1:1420";

/** URL for the browser-mock profile at a given `tab=` id (shim-normalized). */
export function mockUrl(tab: string): string {
  return `${MOCK_URL}/?mode=browser-mock&tab=${tab}`;
}

/**
 * Open the app and wait until the shell finished booting over the mocked IPC
 * (the active panel's `<h1>` only renders after the project state arrives).
 *
 * The explicit timeout keeps the helper load-robust: under CPU contention
 * webkit can exceed the default 5s expect window before the first panel
 * paints.
 */
export const BOOT_TIMEOUT_MS = 15_000;

export async function boot(page: Page, tab: string = "source_images"): Promise<void> {
  await page.goto(mockUrl(tab));
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible({ timeout: BOOT_TIMEOUT_MS });
}

export const isMac = process.platform === "darwin";

/**
 * `Mod` in the app keymap (src/shortcuts/keys.ts) is Cmd on macOS-like
 * platforms and Ctrl everywhere else — matching `eventToKeyCombo`.
 */
export const modKey = isMac ? "Meta" : "Control";

/** Format a `Mod+X` keymap combo the way `formatKeyCombo` renders it. */
export function formatMod(combo: string): string {
  return combo.replace("Mod+", isMac ? "Cmd+" : "Ctrl+");
}

/** The Picture window with its painted photo set (src/profile/pictureScenario.ts).
 * With places for the photos, waits until the panorama is drawn. */
export async function bootPicture(page: Page, query = ""): Promise<void> {
  await page.goto(`${MOCK_URL}/?mode=browser-mock&window=picture&${query}`);
  await expect(page.getByTestId("picture-window")).toBeVisible({ timeout: BOOT_TIMEOUT_MS });
  if (/scene=(start|loose|aligning)/.test(query)) return;
  if (/view=(photos|points)/.test(query)) {
    await expect(page.locator(".pw-status")).toContainText("connected", {
      timeout: BOOT_TIMEOUT_MS,
    });
    return;
  }
  // The settings of the crop are only there in Frame.
  if (/view=(?!frame)/.test(query)) return;
  await expect(page.getByRole("radio", { name: "Clean edges" })).toBeChecked({
    timeout: BOOT_TIMEOUT_MS,
  });
}

/** Counts the updates of React from now on. Call it before the page opens. */
export async function countCommits(page: Page): Promise<() => Promise<number>> {
  await page.addInitScript(() => {
    const counter = window as unknown as Record<string, unknown>;
    counter.commits = 0;
    counter.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
      renderers: new Map(),
      supportsFiber: true,
      inject: () => 1,
      onCommitFiberRoot: () => {
        counter.commits = Number(counter.commits) + 1;
      },
      onPostCommitFiberRoot: () => {},
      onCommitFiberUnmount: () => {},
      checkDCE: () => {},
    };
  });
  return () => page.evaluate(() => (window as unknown as { commits: number }).commits);
}
