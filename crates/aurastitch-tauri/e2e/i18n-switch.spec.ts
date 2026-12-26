import { expect, test } from "@playwright/test";
import { boot } from "./harness";

// Mechanism assertion: the spec asserts that switching the
// language preference re-translates the shell live — not specific
// strings. The proof string is the Preferences dialog's Cancel action, which
// has a shipped es translation ("Cancelar"); strings land
// English-only and fall back in es/fr by design.
test("switching language en -> es translates the shell live", async ({ page }) => {
  await boot(page, "source_images");

  // Open Preferences via the in-window menu bar (browser-mock's native-menu
  // equivalent), Tools ▸ Preferences — the 7-tab dialog.
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  await page.getByRole("button", { name: /^Preferences/ }).click();
  // The dialog chrome translates live once the language switches — match
  // either language (mechanism assertion, not specific strings).
  const preferences = page.getByRole("dialog", { name: /Prefer(encias|ences)/ });
  await expect(preferences).toBeVisible();

  // Language is a plain <select> carrying the "Language" accessible name.
  const languageSelect = preferences.getByRole("combobox", { name: "Language" });
  await expect(languageSelect).toHaveValue("en");
  await languageSelect.selectOption("es");

  // Translated shell strings appear immediately (the draft preference drives
  // the i18n context without a reload).
  await expect(
    preferences.getByRole("button", { name: "Cancelar", exact: true })
  ).toBeVisible();
  await expect(preferences.getByRole("button", { name: "Cancel", exact: true })).toBeHidden();

  await preferences.getByRole("button", { name: "OK", exact: true }).click();
  await expect(preferences).toBeHidden();
  await expect(page.locator("html")).toHaveAttribute("lang", "es");
});
