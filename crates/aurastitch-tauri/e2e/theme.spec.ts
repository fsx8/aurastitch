import { expect, test } from "@playwright/test";
import { boot } from "./harness";

const THEME_KEY = "aurastitch.theme";

// The header theme toggle is retired (no theme switch UI
// until the E6 Preferences dialog). The shell defaults to dark and honors a
// pre-E1 stored value.
test("theme defaults to dark and honors a stored preference across reload", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await boot(page, "source_images");

  // Dark default even with a light system scheme.
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  expect(await page.evaluate((key) => localStorage.getItem(key), THEME_KEY)).toBeNull();

  // A stored pre-E1 preference wins over the dark default.
  await page.evaluate((key) => localStorage.setItem(key, "light"), THEME_KEY);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  // And a stored dark preference flips it back.
  await page.evaluate((key) => localStorage.setItem(key, "dark"), THEME_KEY);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
});
