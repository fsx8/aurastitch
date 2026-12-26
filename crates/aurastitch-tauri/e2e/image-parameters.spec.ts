import { expect, test } from "@playwright/test";
import { boot } from "./harness";

/**
 * Image Parameters panel golden flow.
 *
 * Drives the real browser shell over the browser-mock profile (the mock
 * project carries a camera_solution with per-image poses, response curves,
 * and photo EXIF). Role/text assertions only; the pixel drift baselines live
 * in shell-screenshots.spec.ts (chromium-only `shots` project).
 */

test.describe("Image Parameters panel", () => {
  test("?tab=image_parameters lands on the table", async ({ page }) => {
    await boot(page, "image_parameters");
    await expect(page.getByRole("heading", { level: 1, name: "Image Parameters" })).toBeVisible();
    const table = page.getByTestId("image-parameters-panel");
    await expect(table).toBeVisible();
    for (const header of [
      "Image",
      "Warped",
      "Yaw",
      "Pitch",
      "Roll",
      "Exposure",
      "Aperture",
      "ISO",
      "EV",
      "Exp. offset",
      "White balance",
      "Flare",
      "Camera Curve",
    ]) {
      await expect(table.getByRole("columnheader", { name: header, exact: true })).toBeVisible();
    }
    // The first row carries the blue selection.
    await expect(table.locator("tr[data-image-id]").first()).toHaveClass(/pt-ip-row-selected/);
  });

  test("EXIF columns are read-only text and flare is disabled with its tooltip", async ({
    page,
  }) => {
    await boot(page, "image_parameters");
    const firstRow = page.locator("tr[data-image-id]").first();
    await expect(firstRow).toBeVisible();
    // Exposure renders as the EXIF shutter fraction; aperture/iso as numbers.
    await expect(firstRow).toContainText("1/200");
    // Flare ships disabled: static 0 with a tooltip.
    const flare = firstRow.getByTitle("Flare correction is not supported yet (disabled).");
    await expect(flare).toHaveText("0");
  });

  test("double-click opens the full-precision inline editor and commits a pose", async ({
    page,
  }) => {
    await boot(page, "image_parameters");
    const firstRow = page.locator("tr[data-image-id]").first();
    const yawCell = firstRow.locator("td").nth(3);
    await yawCell.locator(".pt-ip-cell-text").dblclick();
    const editor = firstRow.getByRole("textbox", { name: /Yaw — / });
    await expect(editor).toBeVisible();
    // The draft starts at the stored pose at full precision (the resting cell
    // shows the rounded value, the editor reveals full precision).
    const draft = await editor.inputValue();
    expect(draft.length).toBeGreaterThan(1);
    // Comma-locale input is accepted.
    await editor.fill("-31,25");
    await editor.press("Enter");
    await expect(editor).toBeHidden();
    // Re-open: the committed pose reads back at full precision (decomposed
    // from the stored rotation matrix, so within f64 round-trip error).
    await yawCell.locator(".pt-ip-cell-text").dblclick();
    await expect(editor).toBeVisible();
    const readBack = Number((await editor.inputValue()).replace(/^([+-]?\d+),(\d+)$/, "$1.$2"));
    expect(Math.abs(readBack - -31.25)).toBeLessThan(1e-9);
    await editor.press("Escape");
  });

  test("camera curve dropdown switches through the photometric command", async ({ page }) => {
    await boot(page, "image_parameters");
    const firstRow = page.locator("tr[data-image-id]").first();
    const curve = firstRow.getByRole("combobox", { name: /Camera Curve — / });
    await expect(curve).toBeVisible();
    await curve.selectOption("linear");
    await expect(curve).toHaveValue("linear");
    await curve.selectOption("auto");
    await expect(curve).toHaveValue("auto");
  });

  test("the warped column renders on the checkerboard backing", async ({ page }) => {
    await boot(page, "image_parameters");
    const warped = page.locator('[data-testid="image-parameters-panel"] .pt-ip-warped').first();
    await expect(warped).toBeVisible();
    await expect(warped).toHaveClass(/pt-checker/);
  });
});
