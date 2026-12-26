import { expect, test } from "@playwright/test";
import { boot } from "./harness";

// Project save (dirty-flow) and the recovery-point window were only
// partially covered (dirty flag asserted in mask-brush; save never clicked;
// recovery never opened). The browser-mock project_save clears the dirty
// flag and returns a synthetic saved path; recovery_available is true with
// an empty point list, so the autosave affordance is the assertable surface.

test("save project clears the dirty flag through the real save flow", async ({ page }) => {
  await boot(page, "project_assistant");
  // Make the project dirty with a cheap project mutation: the Create
  // panel's output color space writes project_set_output_color_profiles.
  await page.getByRole("button", { name: "Create panorama…", exact: true }).click();
  const colorSpace = page.getByRole("combobox", { name: "Output color space:" });
  await colorSpace.waitFor({ timeout: 15_000 });
  const before = await colorSpace.inputValue();
  await colorSpace.selectOption(before === "srgb" ? "display_p3" : "srgb");
  await expect(page).toHaveTitle(/^\* /);
  await expect(page.getByRole("button", { name: "Save Project", exact: true })).toBeEnabled();

  await page.getByRole("button", { name: "Save Project", exact: true }).click();

  await expect(page).not.toHaveTitle(/^\* /);
  await expect(page.getByRole("button", { name: "Save Project", exact: true })).toBeDisabled();
});

test("restore recovery point window opens with the autosave affordance", async ({ page }) => {
  await boot(page, "source_images");
  await page.getByRole("button", { name: "File" }).click();
  await page.getByRole("button", { name: "Restore Recovery Point..." }).click();

  const dialog = page.getByRole("dialog", { name: "Restore Recovery Point..." });
  await expect(dialog).toBeVisible();
  // Empty point list: the autosave restore + dismiss affordances remain.
  await expect(dialog.getByRole("button", { name: "Restore autosave" })).toBeVisible();
  await dialog.getByRole("button", { name: "Dismiss" }).click();
  await expect(dialog).toBeHidden();
});
