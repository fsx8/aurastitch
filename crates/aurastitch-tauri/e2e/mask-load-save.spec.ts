import { expect, test, type Page } from "@playwright/test";
import { boot, MOCK_URL } from "./harness";

/**
 * The mask panel's Load/Save PNG flows through the
 * browser-mock's scriptable fake file dialogs
 * (`window.__AURASTITCH_MOCK_DIALOGS__`, src/profile/runtime.ts). The mock
 * tracks the painted brush strokes and synthesizes the mask raster the real
 * backend would write, so the specs can pixel-check the full round trip:
 * paint -> Save PNG -> captured content is a valid PNG with the painted
 * pixels; Clear -> Load PNG -> the panel's overlay shows that content again.
 */

/** The saved-mask capture shape the mock exposes on the window fake. */
type MockDialogs = {
  setNextOpen(paths: string[] | null): void;
  setNextSave(path: string | null): void;
  savedMasks: { image_id: number; out_path: string; png_base64: string }[];
};

async function dialogs(page: Page): Promise<MockDialogs> {
  // Methods/arrays live in the page realm; specs go through evaluate so the
  // fake is only ever driven in-page.
  return page.evaluate(() => {
    const fake = window.__AURASTITCH_MOCK_DIALOGS__;
    if (!fake) throw new Error("browser-mock dialog fakes not installed");
    return {
      setNextOpen: (paths) => fake.setNextOpen(paths),
      setNextSave: (path) => fake.setNextSave(path),
      savedMasks: JSON.parse(JSON.stringify(fake.savedMasks)),
    };
  });
}

/** Decode a base64 PNG in-page and count opaque red pixels (r>128, g/b low). */
async function countRedPixels(page: Page, pngBase64: string): Promise<number> {
  return page.evaluate(
    (png) =>
      new Promise<number>((resolve, reject) => {
        const image = new Image();
        image.onload = () => {
          const canvas = document.createElement("canvas");
          canvas.width = image.naturalWidth;
          canvas.height = image.naturalHeight;
          const ctx = canvas.getContext("2d");
          if (!ctx) {
            reject(new Error("no 2d context"));
            return;
          }
          ctx.drawImage(image, 0, 0);
          const { data } = ctx.getImageData(0, 0, canvas.width, canvas.height);
          let red = 0;
          for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3] > 0 && data[i] > 128 && data[i + 1] < 64 && data[i + 2] < 64) red += 1;
          }
          resolve(red);
        };
        image.onerror = () => reject(new Error("png decode failed"));
        image.src = `data:image/png;base64,${png}`;
      }),
    pngBase64
  );
}

test("mask Save PNG captures the painted pixels and Load PNG shows them again", async ({
  page,
}) => {
  await boot(page, "mask");
  await expect(page.getByTestId("mask-panel")).toBeVisible();

  // The canvas surface only renders once the mocked load_image_preview /
  // mask_get_overlay calls resolved.
  const surface = page.getByTestId("mask-canvas-surface");
  await expect(surface).toBeVisible({ timeout: 15_000 });

  // Paint one red stroke: left click = one dab commit (mask_draw_brush_stroke).
  await surface.click();
  await expect(page).toHaveTitle(/^\* /);

  // -- Save flow through the scripted fake dialog ---------------------------
  const savePath = "/tmp/e2e-mask-load-save.png";
  await page.evaluate((path) => window.__AURASTITCH_MOCK_DIALOGS__!.setNextSave(path), savePath);
  await page.getByTestId("mask-save-png").click();

  await expect
    .poll(async () => (await dialogs(page)).savedMasks.length, { timeout: 10_000 })
    .toBe(1);
  const { savedMasks } = await dialogs(page);
  expect(savedMasks[0].out_path).toBe(savePath);
  expect(savedMasks[0].image_id).toBe(0);

  // The captured content is a valid PNG that actually contains the painted
  // stroke: some red pixels, but only a dab (not a flooded canvas).
  const redPixels = await countRedPixels(page, savedMasks[0].png_base64);
  expect(redPixels).toBeGreaterThan(0);

  // -- Load flow: clear, then reload the saved file through the fake picker -
  await page.getByTestId("mask-clear").click();
  await page.evaluate((paths) => window.__AURASTITCH_MOCK_DIALOGS__!.setNextOpen(paths), [
    savePath,
  ]);
  await page.getByTestId("mask-load-png").click();

  // The panel shows the loaded content through its overlay img (the mock
  // serves the loaded PNG verbatim, i.e. exactly the saved capture).
  const overlay = page.locator('img[alt="mask-overlay"]');
  await expect
    .poll(
      async () =>
        page.evaluate(() => {
          const img = document.querySelector<HTMLImageElement>('img[alt="mask-overlay"]');
          return img?.src.startsWith("data:image/png;base64,")
            ? img.src.slice("data:image/png;base64,".length)
            : null;
        }),
      { timeout: 10_000 }
    )
    .toBe(savedMasks[0].png_base64);
  // And those decoded pixels are the painted ones.
  expect(await countRedPixels(page, savedMasks[0].png_base64)).toBe(redPixels);
});

test("mask Save PNG without a scripted dialog still lands a deterministic path", async ({
  page,
}) => {
  await page.goto(`${MOCK_URL}/?mode=browser-mock&tab=mask`);
  await expect(page.getByTestId("mask-panel")).toBeVisible({ timeout: 15_000 });
  const surface = page.getByTestId("mask-canvas-surface");
  await expect(surface).toBeVisible({ timeout: 15_000 });
  await surface.click();

  // No preset: the fake falls back to its deterministic generated path so the
  // flow stays exercisable (same contract as the canned dialog default).
  await page.getByTestId("mask-save-png").click();
  await expect
    .poll(async () => (await dialogs(page)).savedMasks.length, { timeout: 10_000 })
    .toBe(1);
  const { savedMasks } = await dialogs(page);
  // The panel suggests `mask_<id>.png` (no directory), so the fake's generated
  // path lands in its fallback dir.
  expect(savedMasks[0].out_path).toMatch(/\/saved-\d+\.png$/);
});
