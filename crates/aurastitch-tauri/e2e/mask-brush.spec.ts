import { expect, test } from "@playwright/test";
import { boot } from "./harness";

test("mask brush paints on the real canvas and marks the project dirty", async ({ page }) => {
  // The mask brush lives in the Panorama Editor window's
  // AuraStitch section (the MaskingTab chrome retired with the rehost).
  await boot(page);
  await page.getByRole("button", { name: "Panorama Editor" }).first().click();
  await expect(page.getByTestId("panorama-editor-window")).toBeVisible();

  // The AuraStitch quieter tool group hosts the mask brush; selecting it
  // opens the AuraStitch section with the rehosted masking tools.
  await page.getByRole("button", { name: "Mask brush" }).click();

  // The mask canvas surface carries the brush handlers; it only renders once
  // the mocked load_image_preview / mask_get_overlay calls resolved.
  const surface = page.getByTestId("mask-canvas-surface");
  await expect(surface).toBeVisible({ timeout: 15_000 });

  // Nothing painted yet: the project is clean (no dirty `*` in the title).
  await expect(page).toHaveTitle(/^[^*]/);

  // A left click on the canvas = one brush stroke (mask_draw_brush IPC).
  await surface.click();

  // The painted stroke flipped the project to dirty: the `*` marker appears
  // in the window title and the toolbar Save button enables.
  await expect(page).toHaveTitle(/^\* /);
  await expect(page.getByRole("button", { name: "Save Project", exact: true })).toBeEnabled();
});
