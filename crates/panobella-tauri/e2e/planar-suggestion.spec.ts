import { expect, test } from "@playwright/test";
import { BOOT_TIMEOUT_MS, mockUrl } from "./harness";

test.describe("PlanarMosaic suggestion banner", () => {
  // The browser-mock seed (`&planar-suggest=1`) makes the align job's
  // structured result carry the backend's poor-rotation-only-solve flag —
  // the same `suggest_planar_mosaic` field the real jobs.rs align job
  // derives from the pipeline's run-report warning. The mock job ages from
  // queued to succeeded through the progress dialog's poll (~12s), feeding
  // the same store path the real job event stream uses.

  test("a poor rotation-only align raises the dismissible suggestion", async ({ page }) => {
    await page.goto(`${mockUrl("source_images")}&planar-suggest=1`);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible({
      timeout: BOOT_TIMEOUT_MS,
    });

    await page.getByRole("button", { name: "Align Project" }).click();

    // The modal progress dialog tracks the align job to completion.
    const progressDialog = page.getByTestId("job-progress-dialog");
    await expect(progressDialog).toBeVisible({ timeout: 15_000 });
    await expect(progressDialog).toBeHidden({ timeout: 30_000 });

    const banner = page.getByTestId("planar-suggestion-banner");
    await expect(banner).toBeVisible();
    await expect(banner).toContainText("PlanarMosaic");
    await expect(banner).toContainText("6.3px");

    // Dismiss (per-solve, persisted through the warning-ack preference).
    await banner.getByRole("button", { name: "Dismiss" }).click();
    await expect(banner).toBeHidden();
  });

  test("the suggestion offers switching the project to PlanarMosaic", async ({ page }) => {
    await page.goto(`${mockUrl("source_images")}&planar-suggest=1`);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible({
      timeout: BOOT_TIMEOUT_MS,
    });

    await page.getByRole("button", { name: "Align Project" }).click();
    const progressDialog = page.getByTestId("job-progress-dialog");
    await expect(progressDialog).toBeVisible({ timeout: 15_000 });
    await expect(progressDialog).toBeHidden({ timeout: 30_000 });

    const banner = page.getByTestId("planar-suggestion-banner");
    await expect(banner).toBeVisible();

    // The offered action switches the mode explicitly (never automatic);
    // the applied state marks the project dirty (window title star).
    await banner.getByRole("button", { name: "Switch to PlanarMosaic" }).click();
    await expect(banner).toBeHidden();
    await expect(page).toHaveTitle(/^\* /);
  });
});
