import { expect, test } from "@playwright/test";
import { bootPicture } from "./harness";

/** The Picture window in its two smallest sizes and both themes. */

for (const [width, height] of [
  [1280, 800],
  [1000, 700],
]) {
  for (const theme of ["dark", "light"] as const) {
    test(`Picture window ${width} x ${height}, ${theme}`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: theme });
      const shot = (scene: string) => `picture-${scene}-${width}-${theme}.png`;

      await bootPicture(page, "scene=start");
      await expect(page.locator(".pw-recent img")).toHaveCount(4);
      await expect(page).toHaveScreenshot(shot("start"));

      await bootPicture(page);
      await expect(page.locator(".pw-thumb img")).toHaveCount(6);
      // The small projection pictures and the engine frame follow when the
      // stage has come to rest.
      await page.waitForTimeout(1500);
      await expect(page).toHaveScreenshot(shot("frame"));
    });
  }
}
