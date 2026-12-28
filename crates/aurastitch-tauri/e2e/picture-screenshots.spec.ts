import { expect, type Page, test } from "@playwright/test";
import { bootPicture } from "./harness";

/** The Picture window in its two smallest sizes and both themes. */

for (const [width, height] of [
  [1280, 800],
  [1000, 700],
]) {
  for (const theme of ["dark", "light"] as const) {
    const shot = (scene: string) => `picture-${scene}-${width}-${theme}.png`;
    const name = `Picture window ${width} x ${height}, ${theme}`;
    const prepare = async (page: Page) => {
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: theme });
    };

    test(`${name}: start, Frame and Photos`, async ({ page }) => {
      await prepare(page);
      await bootPicture(page, "scene=start");
      await expect(page.locator(".pw-recent img")).toHaveCount(4);
      await expect(page).toHaveScreenshot(shot("start"));

      await bootPicture(page);
      await expect(page.locator(".pw-thumb img")).toHaveCount(6);
      // The small projection pictures and the engine frame follow when the
      // stage has come to rest.
      await page.waitForTimeout(1500);
      await expect(page).toHaveScreenshot(shot("frame"));

      await page.keyboard.press("2");
      await page.getByRole("option", { name: /Photo 2/ }).click();
      await page.mouse.move(5, 5);
      await page.waitForTimeout(800);
      await expect(page).toHaveScreenshot(shot("photos"));

      await page.getByRole("button", { name: "Table of all photos" }).click();
      await expect(page.locator(".pw-all tbody img")).toHaveCount(6);
      await expect(page).toHaveScreenshot(shot("all-photos"));
    });

    test(`${name}: a photo that does not connect`, async ({ page }) => {
      await prepare(page);
      await bootPicture(page, "scene=problem");
      await expect(page.locator(".pw-unplaced img")).toBeVisible();
      await page.waitForTimeout(1500);
      await expect(page).toHaveScreenshot(shot("problem"));
    });

    test(`${name}: Seams and Masks`, async ({ page }) => {
      await prepare(page);
      await bootPicture(page, "view=seams");
      await expect(page.locator(".pw-seamlines path[d^=M]").first()).toBeAttached();
      await page.waitForTimeout(1500);
      const stage = (await page.getByTestId("seam-layer").boundingBox())!;
      await page.mouse.click(stage.x + stage.width * 0.76, stage.y + stage.height * 0.49);
      await expect(page.getByRole("dialog")).toBeVisible();
      await expect(page).toHaveScreenshot(shot("seams"));

      await bootPicture(page, "view=masks");
      await expect(page.locator(".pw-maskphoto[data-ready] img")).toBeVisible();
      const photo = (await page.locator(".pw-maskphoto").boundingBox())!;
      await page.mouse.move(photo.x + photo.width * 0.72, photo.y + photo.height * 0.72);
      await page.mouse.down();
      await page.mouse.move(photo.x + photo.width * 0.72, photo.y + photo.height * 0.88, {
        steps: 8,
      });
      await page.mouse.up();
      await expect(page.getByRole("button", { name: "Clear mask" })).toBeVisible();
      await expect(page).toHaveScreenshot(shot("masks"));
    });
  }
}
