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

test("the accent applies at once, by keyboard too, and Cancel takes it back", async ({ page }) => {
  await boot(page, "lens_settings");
  const accent = () => page.locator("html");
  await expect(accent()).toHaveAttribute("data-accent", "blue");
  await page.locator(".pt-menubar").getByRole("button", { name: "Tools", exact: true }).click();
  await page.getByRole("button", { name: /^Preferences/ }).click();
  const choice = page.getByRole("radiogroup", { name: "Accent color" });
  await expect(choice.getByRole("radio", { name: "Blue" })).toBeChecked();

  await choice.getByRole("radio", { name: "Blue" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(choice.getByRole("radio", { name: "Pink" })).toBeFocused();
  await expect(choice.getByRole("radio", { name: "Pink" })).toBeChecked();
  await expect(accent()).toHaveAttribute("data-accent", "pink");

  await page.getByTestId("preferences-dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(accent()).toHaveAttribute("data-accent", "blue");
});

test("the accent of the last start is there before the preferences are read", async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem("aurastitch.accent", "orange");
    const seen: Array<string | null> = [];
    (window as unknown as { seenAccents: typeof seen }).seenAccents = seen;
    new MutationObserver(() => seen.push(document.documentElement.dataset.accent ?? null)).observe(
      document,
      { attributes: true, subtree: true, attributeFilter: ["data-accent"] },
    );
  });
  await boot(page, "lens_settings");
  const seen = await page.evaluate(
    () => (window as unknown as { seenAccents: Array<string | null> }).seenAccents,
  );
  expect(seen[0]).toBe("orange");
});
