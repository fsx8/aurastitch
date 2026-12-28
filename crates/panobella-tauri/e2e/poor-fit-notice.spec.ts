import { expect, test } from "@playwright/test";
import { BOOT_TIMEOUT_MS, mockUrl } from "./harness";

test.describe("Poor-fit notice", () => {
  // The browser-mock seed (`&poor-fit=1`) makes the align job's
  // structured result carry the backend's poor-solve flag —
  // the same `poor_fit` field the real jobs.rs align job
  // derives from the pipeline's run-report warning. The mock job ages from
  // queued to succeeded through the progress dialog's poll (~12s), feeding
  // the same store path the real job event stream uses.

  test("a poor align raises a dismissible notice that offers no other mode", async ({ page }) => {
    await page.goto(`${mockUrl("source_images")}&poor-fit=1`);
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible({
      timeout: BOOT_TIMEOUT_MS,
    });

    await page.getByRole("button", { name: "Align Project" }).click();

    // The modal progress dialog tracks the align job to completion.
    const progressDialog = page.getByTestId("job-progress-dialog");
    await expect(progressDialog).toBeVisible({ timeout: 15_000 });
    await expect(progressDialog).toBeHidden({ timeout: 30_000 });

    const banner = page.getByTestId("poor-fit-banner");
    await expect(banner).toBeVisible();
    await expect(banner).toContainText("Points");
    await expect(banner).not.toContainText("PlanarMosaic");
    await expect(banner).toContainText("6.3px");

    // Dismiss (per-solve, persisted through the warning-ack preference).
    await banner.getByRole("button", { name: "Dismiss" }).click();
    await expect(banner).toBeHidden();
  });
});
