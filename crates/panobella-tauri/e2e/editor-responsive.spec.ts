import { expect, test } from "@playwright/test";
import { boot } from "./harness";

test("Detail Viewer preserves useful image space at narrow and wide widths", async ({ page }) => {
  await boot(page, "source_images");
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  await page.getByRole("button", { name: "Detail Viewer", exact: true }).click();
  const frame = page.locator('[data-pt-window="detail_viewer"]');
  const canvas = page.getByTestId("dv-canvas");
  const sidebar = page.getByTestId("dv-sidebar");
  await expect(canvas).toBeVisible();
  const smallCanvas = (await canvas.boundingBox())!;
  const smallSidebar = (await sidebar.boundingBox())!;
  expect(smallCanvas.width).toBeGreaterThan(300);
  expect(smallCanvas.height).toBeGreaterThan(100);
  expect(smallSidebar.y).toBeGreaterThanOrEqual(smallCanvas.y + smallCanvas.height - 1);

  await frame.evaluate((element) => {
    element.style.width = "800px";
    element.style.left = "0px";
  });
  await expect.poll(async () => (await canvas.boundingBox())!.width).toBeGreaterThan(500);
  const wideCanvas = (await canvas.boundingBox())!;
  const wideSidebar = (await sidebar.boundingBox())!;
  expect(wideSidebar.x).toBeGreaterThanOrEqual(wideCanvas.x + wideCanvas.width - 1);
});

test("narrow Panorama Editor can reveal its last toolbar command", async ({ page }) => {
  await boot(page, "source_images");
  await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
  const frame = page.locator('[data-pt-window="panorama_editor"]');
  await frame.evaluate((element) => {
    element.style.width = "300px";
  });
  const toolbar = page.getByTestId("panorama-editor-window").locator(":scope > .pt-toolbar");
  const last = toolbar.locator("button").last();
  await last.focus();
  await last.scrollIntoViewIfNeeded();
  const bounds = (await toolbar.boundingBox())!;
  const button = (await last.boundingBox())!;
  expect(button.x).toBeGreaterThanOrEqual(bounds.x - 1);
  expect(button.x + button.width).toBeLessThanOrEqual(bounds.x + bounds.width + 1);
});
