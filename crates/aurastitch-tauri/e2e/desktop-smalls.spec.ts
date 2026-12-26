import { expect, test } from "@playwright/test";
import { boot } from "./harness";

/**
 * Golden flows over the browser-mock
 * profile:
 * - CP panel ▸ Cleanup non-adjacent (form dialog → cp_cleanup_non_adjacent →
 *   status-line readout);
 * - Panorama Editor ▸ Color sampler: toolbar toggle → canvas
 *   click → `sample_pixel_color` readout, ESC exits.
 */

test("CP cleanup non-adjacent: dialog, run, and the removed-count readout", async ({ page }) => {
  await boot(page, "control_points");
  await expect(page.getByTestId("control-points-panel")).toBeVisible();

  // The tools row hosts the cleanup action (the Control Point Editor's
  // cleanup parity); it opens the limits dialog.
  await page.getByTestId("cp-tool-cleanup").click();
  const dialog = page.getByRole("dialog", { name: "Cleanup non-adjacent control points" });
  await expect(dialog).toBeVisible();

  // Both limits empty is a no-op — the confirm stays disabled until at least
  // one limit is set.
  await expect(dialog.getByRole("button", { name: "Cleanup" })).toBeDisabled();
  await dialog.getByLabel("Max image index distance").fill("2");
  await dialog.getByRole("button", { name: "Cleanup" }).click();

  // The result lands on the shell's status line (removed/before/after from
  // the mocked cp_cleanup_non_adjacent run).
  await expect(page.locator(".pt-prose-error")).toContainText(
    /Cleanup removed \d+ control points \(\d+ → \d+\)\./,
  );
});

test("Color sampler: toolbar toggle, canvas click readout, ESC exits", async ({ page }) => {
  await boot(page);
  await page.getByRole("button", { name: "Panorama Editor" }).first().click();
  await expect(page.getByTestId("panorama-editor-window")).toBeVisible();

  const sampler = page
    .getByTestId("panorama-editor-window")
    .getByRole("button", { name: "Color sampler" });
  await sampler.click();
  await expect(sampler).toHaveAttribute("aria-pressed", "true");

  // A click on the canvas samples through sample_pixel_color (browser-mock
  // returns a deterministic triple derived from the pick) and the readout
  // reports 8-bit + float + coordinates + the preview-mode label.
  await page.getByTestId("pe-canvas").click();
  const readout = page.getByTestId("pe-sampler-readout");
  await expect(readout).toBeVisible();
  await expect(readout.getByTestId("pe-sampler-rgb8")).toContainText(/\d+, \d+, \d+/);
  await expect(readout.getByTestId("pe-sampler-float")).toContainText(/float: /);
  await expect(readout.getByTestId("pe-sampler-coords")).toContainText(/uv: /);
  await expect(readout.getByTestId("pe-sampler-mode")).toContainText("display-referred preview");

  // ESC leaves the sampler tool.
  await page.keyboard.press("Escape");
  await expect(sampler).toHaveAttribute("aria-pressed", "false");
});
