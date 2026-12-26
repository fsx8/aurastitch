import { expect, test } from "@playwright/test";
import { boot } from "./harness";

/**
 * GL accumulate regression: the blended
 * and seams modes accumulate per-image sample passes into the RGBA16F target
 * (gl.BLEND ONE,ONE) — the canvas must show many distinct image
 * contributions, not just the last-drawn image. Chromium-only (shots
 * project): needs real WebGL2.
 *
 * Pixel evidence: an element screenshot of the live canvas is decoded in the
 * page (2D canvas + getImageData) and reduced to (opaque ratio, distinct
 * color count). The browser-mock mosaic blends 169 synthetic per-image
 * thumbnails (distinct flat hues), so a correct accumulate yields thousands
 * of distinct colors over most of the canvas; the broken replace-texel
 * behavior leaves only the last image's flat texture (a handful of colors).
 */

test("blended + seams modes accumulate multiple image contributions", async ({ page }) => {
  await boot(page, "source_images");
  await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
  await expect(page.getByTestId("panorama-editor-window")).toBeVisible();
  // The live renderer (not the compat engine-frame fallback).
  await expect(page.getByTestId("pe-canvas")).toHaveAttribute("data-pe-renderer", "webgl2");
  await page.waitForFunction(() => {
    const canvas = document.querySelector(".pe-canvas") as HTMLCanvasElement | null;
    return !!canvas && canvas.width > 0 && canvas.height > 0;
  });
  await page.waitForTimeout(500);

  const canvasStats = async (): Promise<{ opaqueRatio: number; distinct: number }> => {
    const shot = await page.locator('[data-testid="pe-canvas"]').screenshot();
    return page.evaluate(async (b64) => {
      const img = new Image();
      await new Promise((resolve, reject) => {
        img.onload = resolve;
        img.onerror = reject;
        img.src = `data:image/png;base64,${b64}`;
      });
      const c = document.createElement("canvas");
      c.width = img.naturalWidth;
      c.height = img.naturalHeight;
      const ctx = c.getContext("2d");
      if (!ctx) throw new Error("no 2d context");
      ctx.drawImage(img, 0, 0);
      const data = ctx.getImageData(0, 0, c.width, c.height).data;
      const colors = new Set<number>();
      let opaque = 0;
      let total = 0;
      for (let i = 0; i < data.length; i += 4) {
        total++;
        if (data[i + 3] < 16) continue; // transparent → checkerboard underneath
        opaque++;
        colors.add(((data[i] >> 3) << 10) | ((data[i + 1] >> 3) << 5) | (data[i + 2] >> 3));
      }
      return { opaqueRatio: opaque / total, distinct: colors.size };
    }, shot.toString("base64"));
  };

  // Warped (per-image draws): the mosaic baseline for comparison.
  await page.getByRole("button", { name: "Warped" }).click();
  await page.waitForTimeout(400);
  const warped = await canvasStats();

  // Blended (accumulate + normalize): must show the full multi-image mosaic.
  await page.getByRole("button", { name: "Blended" }).click();
  await page.waitForTimeout(400);
  const blended = await canvasStats();

  // Seams (same accumulation base + label-boundary lines).
  await page.getByRole("button", { name: "Seams" }).click();
  await page.waitForTimeout(400);
  const seams = await canvasStats();

  for (const [mode, stats] of [
    ["warped", warped],
    ["blended", blended],
    ["seams", seams],
  ] as const) {
    expect(stats.opaqueRatio, `${mode}: mosaic coverage`).toBeGreaterThan(0.1);
    expect(stats.distinct, `${mode}: multi-image contributions`).toBeGreaterThan(50);
  }
});
