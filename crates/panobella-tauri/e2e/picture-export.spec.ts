import { expect, test } from "@playwright/test";

const URL = "http://127.0.0.1:1420/?mode=browser-mock&window=picture&scene=finished";

test("export starts with JPEG, and half size goes back to full", async ({ page }) => {
  await page.goto(URL);
  await page.getByRole("button", { name: "Export", exact: true }).click();
  await expect(page.getByRole("radio", { name: "JPEG" })).toBeChecked();
  const size = page.locator(".pw-sec h2 small");
  const full = await size.textContent();
  await page.getByRole("radio", { name: "Half" }).click();
  await expect(size).not.toHaveText(full!);
  await page.getByRole("radio", { name: "Full" }).click();
  // The canvas has a largest size, so a pixel can be lost to rounding.
  await expect(size).toHaveText(/^12,96\d × 4,89\d$/);
  await page.getByRole("button", { name: "Export JPEG" }).click();
  await expect(page.getByTestId("job-progress-dialog")).toBeVisible();
});

test("a chosen format is there again after a reload", async ({ page }) => {
  await page.goto(URL);
  await page.getByRole("button", { name: "Export", exact: true }).click();
  await page.getByRole("radio", { name: "TIFF" }).click();
  await page.reload();
  await page.getByRole("button", { name: "Export", exact: true }).click();
  await expect(page.getByRole("button", { name: "Export TIFF" })).toBeVisible();
});

test("JPEG says that empty parts are filled, and can crop them away", async ({ page }) => {
  await page.goto(URL);
  await page.getByRole("radio", { name: "Everything" }).click();
  await page.getByRole("button", { name: "Export", exact: true }).click();
  const note = page.getByText("A JPEG cannot be transparent");
  await expect(note).toBeVisible();
  await page.getByRole("button", { name: "Crop to clean edges" }).click();
  await expect(note).toBeHidden();
});

test("a project that was never saved goes beside the first photo", async ({ page }) => {
  await page.goto(URL.replace("scene=finished", "scene=loose"));
  await page.getByRole("button", { name: "Export", exact: true }).click();
  const folder = page.locator(".pw-fact", { hasText: "Save in" }).locator("span").last();
  await expect(folder).not.toHaveText("The project's folder");
  const full = (await folder.getAttribute("title"))!;
  await expect(folder).toHaveText(full.split("/").pop()!);
});
