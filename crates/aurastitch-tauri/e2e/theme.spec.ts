import { expect, test } from "@playwright/test";
import { boot } from "./harness";

const THEME_KEY = "aurastitch.theme";

// Without a choice the app follows the system, at once. A value that was stored
// before there were preferences still counts as a choice.
test("theme follows the system and honors a stored preference across reload", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await boot(page, "source_images");

  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await page.emulateMedia({ colorScheme: "dark" });
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  expect(await page.evaluate((key) => localStorage.getItem(key), THEME_KEY)).toBeNull();

  // A stored pre-E1 preference wins over the system.
  await page.evaluate((key) => localStorage.setItem(key, "light"), THEME_KEY);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  // And a stored dark preference flips it back.
  await page.evaluate((key) => localStorage.setItem(key, "dark"), THEME_KEY);
  await page.reload();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
});
