import { expect, type Page, test } from "@playwright/test";
import { bootPicture, countCommits, modKey } from "./harness";

const stage = (page: Page) => page.getByTestId("mask-stage");
const clear = (page: Page) => page.getByRole("button", { name: "Clear mask" });

async function open(page: Page, query = "") {
  await bootPicture(page, `view=masks&${query}`);
  await expect(page.locator(".pw-maskphoto[data-ready]")).toBeVisible();
}
async function at(page: Page, u: number, v: number): Promise<[number, number]> {
  const box = (await page.locator(".pw-maskphoto").boundingBox())!;
  return [box.x + box.width * u, box.y + box.height * v];
}
async function paint(page: Page, from: [number, number], to: [number, number]) {
  await page.mouse.move(...(await at(page, ...from)));
  await page.mouse.down();
  await page.mouse.move(...(await at(page, ...to)), { steps: 12 });
  await page.mouse.up();
}
/** How much of a channel is painted at a place of the photo, 0 to 255. */
const painted = (page: Page, kind: "hidden" | "kept", u: number, v: number) =>
  page.getByTestId(`mask-${kind}`).evaluate(
    (canvas: HTMLCanvasElement, [x, y]) => {
      const context = canvas.getContext("2d")!;
      const pixel = [Math.floor(canvas.width * x), Math.floor(canvas.height * y)] as const;
      return context.getImageData(...pixel, 1, 1).data[3];
    },
    [u, v],
  );
/** How much of the photo is covered, in parts of a million. */
const covered = (page: Page) =>
  page.getByTestId("mask-hidden").evaluate((canvas: HTMLCanvasElement) => {
    const { data } = canvas.getContext("2d")!.getImageData(0, 0, canvas.width, canvas.height);
    let sum = 0;
    for (let i = 3; i < data.length; i += 4) sum += data[i];
    return Math.round((sum / 255 / (canvas.width * canvas.height)) * 1e6);
  });
const saved = (page: Page) =>
  page.evaluate(() =>
    window.__AURASTITCH_MOCK_DIALOGS__!.savedMasks.map(({ image_id, out_path }) => ({
      image_id,
      out_path,
    })),
  );

test("a stroke shows at once, stays the same when stored, and is one undo step", async ({
  page,
}) => {
  await open(page);
  await expect(clear(page)).toHaveCount(0);
  await paint(page, [0.3, 0.5], [0.5, 0.5]);
  expect(await painted(page, "hidden", 0.4, 0.5)).toBeGreaterThan(250);
  expect(await painted(page, "kept", 0.4, 0.5)).toBe(0);
  const live = await covered(page);
  await expect(clear(page)).toBeVisible();
  // The stored mask is read when the photo is shown again.
  await page.getByRole("option", { name: /Photo 2/ }).click();
  await expect(clear(page)).toHaveCount(0);
  await page.getByRole("option", { name: /Photo 1/ }).click();
  await expect.poll(() => covered(page)).toBeGreaterThan(live * 0.97);
  expect(await covered(page)).toBeLessThan(live * 1.03);

  await page.keyboard.press(`${modKey}+z`);
  await expect(clear(page)).toHaveCount(0);
  await expect.poll(() => covered(page)).toBe(0);
  await expect(page.getByRole("button", { name: "Undo" })).toBeDisabled();
});

test("keep, erase and fill, by their keys", async ({ page }) => {
  await open(page);
  await paint(page, [0.3, 0.5], [0.5, 0.5]);
  await page.keyboard.press("g");
  await expect(page.getByRole("radio", { name: "Keep" })).toBeChecked();
  await paint(page, [0.4, 0.4], [0.4, 0.6]);
  expect(await painted(page, "kept", 0.4, 0.45)).toBeGreaterThan(250);

  // Erasing takes both away, in one step.
  await page.keyboard.press("e");
  await page.keyboard.press("l");
  await page.keyboard.press("l");
  await paint(page, [0.4, 0.5], [0.41, 0.5]);
  expect(await painted(page, "hidden", 0.4, 0.5)).toBe(0);
  expect(await painted(page, "kept", 0.4, 0.5)).toBe(0);
  await page.keyboard.press(`${modKey}+z`);
  await expect.poll(() => painted(page, "hidden", 0.4, 0.5)).toBeGreaterThan(250);
  await expect.poll(() => painted(page, "kept", 0.4, 0.5)).toBeGreaterThan(250);

  await page.keyboard.press("r");
  await page.keyboard.press("f");
  await expect(page.getByRole("radio", { name: "Fill" })).toBeChecked();
  await page.mouse.click(...(await at(page, 0.8, 0.8)));
  await expect.poll(() => painted(page, "hidden", 0.9, 0.2)).toBe(255);
});

test("a mask is painted with the keyboard alone, on the photo chosen in the strip", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("option", { name: /Photo 1/ }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("heading", { name: "Mask in photo 2" })).toBeVisible();
  await expect(page.locator(".pw-maskphoto[data-ready]")).toBeVisible();
  await page.getByRole("button", { name: "Brush on the photo" }).focus();
  await page.keyboard.down("Space");
  for (let i = 0; i < 6; i += 1) await page.keyboard.press("ArrowRight");
  await page.keyboard.up("Space");
  expect(await painted(page, "hidden", 0.52, 0.5)).toBeGreaterThan(250);
  await expect(clear(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { name: "Mask in photo 2" })).toBeVisible();
});

test("painting follows the pointer without React, and Space moves the photo", async ({ page }) => {
  const commits = await countCommits(page);
  await open(page);
  const [x, y] = await at(page, 0.3, 0.5);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 10, y);
  await page.waitForTimeout(300);
  const settled = await commits();
  for (let step = 2; step <= 30; step += 1) await page.mouse.move(x + step * 6, y);
  expect(await painted(page, "hidden", 0.4, 0.5)).toBeGreaterThan(250);
  expect(await commits()).toBe(settled);
  await page.mouse.up();
  await expect(clear(page)).toBeVisible();

  await page.keyboard.press(`${modKey}+=`);
  await page.keyboard.press(`${modKey}+=`);
  const before = (await page.locator(".pw-maskphoto").boundingBox())!;
  const amount = await covered(page);
  await page.keyboard.down("Space");
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 40, y + 20, { steps: 4 });
  await page.mouse.up();
  await page.keyboard.up("Space");
  const after = (await page.locator(".pw-maskphoto").boundingBox())!;
  expect(after.x - before.x).toBeCloseTo(40, 0);
  expect(await covered(page)).toBe(amount);
});

test("a mask is saved, cleared, loaded, and copied to another photo", async ({ page }) => {
  await open(page);
  await paint(page, [0.3, 0.5], [0.5, 0.5]);
  await expect(clear(page)).toBeVisible();
  const amount = await covered(page);
  const path = "/tmp/e2e-picture-mask.png";
  await page.evaluate((next) => window.__AURASTITCH_MOCK_DIALOGS__!.setNextSave(next), path);
  await page.getByRole("button", { name: "Save PNG" }).click();
  await expect.poll(() => saved(page)).toEqual([{ image_id: 0, out_path: path }]);

  await clear(page).click();
  await expect.poll(() => covered(page)).toBe(0);
  await page.evaluate((next) => window.__AURASTITCH_MOCK_DIALOGS__!.setNextOpen([next]), path);
  await page.getByRole("button", { name: "Load PNG" }).click();
  await expect.poll(() => covered(page)).toBeGreaterThan(amount * 0.9);

  await page.getByRole("button", { name: "Copy", exact: true }).click();
  await page.getByRole("option", { name: /Photo 3/ }).click();
  await expect(page.getByRole("heading", { name: "Mask in photo 3" })).toBeVisible();
  await expect(clear(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Paste", exact: true }).click();
  await expect.poll(() => covered(page)).toBeGreaterThan(amount * 0.9);
});

test("areas without points and suggested masks", async ({ page }) => {
  await open(page);
  await page.getByText("Areas without points").click();
  await page.getByRole("button", { name: "Draw an area" }).click();
  await paint(page, [0.1, 0.1], [0.3, 0.4]);
  await expect(page.locator(".pw-areas li")).toHaveCount(1);
  await expect(clear(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Remove area 1" }).click();
  await expect(page.locator(".pw-areas li")).toHaveCount(0);

  await page.getByText("Suggested masks").click();
  await page.getByRole("button", { name: "Show", exact: true }).click();
  await expect(page.locator(".pw-suggested")).toBeVisible();
  await page.getByRole("button", { name: "Use", exact: true }).click();
  await expect(page.locator(".pw-suggested")).toHaveCount(0);
  await expect.poll(() => covered(page)).toBeGreaterThan(0);
  await expect(stage(page)).toBeVisible();
});
