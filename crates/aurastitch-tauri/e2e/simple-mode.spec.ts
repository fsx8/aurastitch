import { expect, test } from "@playwright/test";
import { boot } from "./harness";

/**
 * Simple mode: the reduced
 * Project-Assistant-centric sidebar, the mode-switch warning (our no-reset
 * deviation, listing the hidden-advanced indicators), lossless switching in
 * both directions, and the "Do not show again" acknowledgement.
 */

test.describe("Simple mode", () => {
  test("switching to Simple raises the mode-switch warning; OK reduces the sidebar", async ({
    page,
  }) => {
    await boot(page, "source_images");

    // Advanced boot: the full 12-panel sidebar.
    const nav = page.getByRole("navigation", { name: "Panels" });
    await expect(nav.locator(".pt-sidebar-item")).toHaveCount(13);
    await expect(page.getByRole("radio", { name: "Switch to Advanced mode" })).toBeChecked();

    // The radio flips only after the mode-switch dialog resolves (OK) — click, then
    // assert the dialog, not the radio state.
    await page.getByRole("radio", { name: "Switch to Simple mode" }).click();

    // The mode-switch PtAlert: no-reset copy + the hidden-advanced indicator list.
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await expect(dialog).toContainText("never resets or loses project data");
    await expect(dialog).toContainText("Currently active advanced settings");

    await dialog.getByRole("button", { name: "OK" }).click();

    // Wizard-flow surfaces only; the switch persisted.
    await expect(nav.locator(".pt-sidebar-item")).toHaveCount(4);
    await expect(page.getByRole("radio", { name: "Switch to Simple mode" })).toBeChecked();
    await expect(nav.locator('[data-panel-id="project_assistant"]')).toBeVisible();
    await expect(nav.locator('[data-panel-id="source_images"]')).toBeVisible();
    await expect(nav.locator('[data-panel-id="preview"]')).toBeVisible();
    await expect(nav.locator('[data-panel-id="create_panorama"]')).toBeVisible();
    await expect(nav.locator('[data-panel-id="control_points"]')).toHaveCount(0);
  });

  test("switching back to Advanced restores the full sidebar without a warning", async ({
    page,
  }) => {
    await boot(page, "source_images");
    // The radio flips only after the mode-switch dialog resolves (OK) — click, then
    // assert the dialog, not the radio state.
    await page.getByRole("radio", { name: "Switch to Simple mode" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "OK" }).click();
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(4);

    // Advanced is lossless and warning-free.
    await page.getByRole("radio", { name: "Switch to Advanced mode" }).click();
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(13);
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
  });

  test("Do not show again suppresses the warning on later switches", async ({ page }) => {
    await boot(page, "source_images");

    // The radio flips only after the mode-switch dialog resolves (OK) — click, then
    // assert the dialog, not the radio state.
    await page.getByRole("radio", { name: "Switch to Simple mode" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("checkbox").check();
    await dialog.getByRole("button", { name: "OK" }).click();
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(4);

    // Round-trip back and forth: no warning the second time.
    await page.getByRole("radio", { name: "Switch to Advanced mode" }).click();
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(13);
    // The radio flips only after the mode-switch dialog resolves (OK) — click, then
    // assert the dialog, not the radio state.
    await page.getByRole("radio", { name: "Switch to Simple mode" }).click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(4);
  });

  test("Cancel keeps Advanced mode and the full sidebar", async ({ page }) => {
    await boot(page, "source_images");
    // The radio flips only after the mode-switch dialog resolves (OK) — click, then
    // assert the dialog, not the radio state.
    await page.getByRole("radio", { name: "Switch to Simple mode" }).click();
    const dialog = page.getByRole("alertdialog");
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "Cancel" }).click();

    await expect(page.getByRole("radio", { name: "Switch to Advanced mode" })).toBeChecked();
    await expect(page.locator(".pt-sidebar-item")).toHaveCount(13);
  });
});
