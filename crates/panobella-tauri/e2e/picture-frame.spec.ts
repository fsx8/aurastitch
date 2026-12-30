import { expect, type Page, test } from "@playwright/test";
import { bootPicture, countCommits, modKey } from "./harness";

const cropSize = async (page: Page): Promise<number[]> => {
  const text = await page.locator(".pw-sec h2 small").last().innerText();
  return text.split("×").map((part) => Number(part.replace(/\D/g, "")));
};
const box = async (page: Page) => {
  const rect = await page.locator(".pw-cropbox").boundingBox();
  if (!rect) throw new Error("no crop on the stage");
  return rect;
};
const status = (page: Page) => page.locator(".pw-status");

test("photos that are added are lined up, and one undo takes that back", async ({ page }) => {
  // Long enough for a slow machine to see the steps.
  await bootPicture(page, "scene=start&align_ms=8000");
  await expect(page.getByRole("heading", { name: "Recent" })).toBeVisible();
  await page.getByRole("button", { name: /Drop the photos of one panorama here/ }).click();
  await expect(page.locator(".pw-progress")).toContainText("Looking for details");
  await expect(page.getByRole("radiogroup", { name: "What to work on" })).toHaveCount(0);
  await expect(status(page)).toContainText("All 6 photos connected", { timeout: 30_000 });
  await expect(page.getByRole("radio", { name: "Everything" })).toBeChecked();

  await page.getByRole("button", { name: "Undo" }).click();
  await expect(status(page)).toContainText("Not lined up yet");
  await page.getByRole("button", { name: "Redo" }).click();
  await expect(status(page)).toContainText("All 6 photos connected");
});

test("Escape stops the alignment and leaves the photos as they were", async ({ page }) => {
  // Long enough for a slow machine to see the steps.
  await bootPicture(page, "scene=start&align_ms=8000");
  await page.getByRole("button", { name: /Drop the photos of one panorama here/ }).click();
  await expect(page.locator(".pw-progress")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.locator(".pw-progress")).toHaveCount(0);
  await expect(status(page)).toContainText("Not lined up yet");
  await page.getByRole("button", { name: "Line up" }).click();
  await expect(status(page)).toContainText("All 6 photos connected", { timeout: 30_000 });
});

test("the crop follows the pointer, exactly and without React", async ({ page }) => {
  const commits = await countCommits(page);
  await bootPicture(page);
  expect(await commits()).toBeGreaterThan(0);
  await page.getByRole("button", { name: "Adjust crop on picture" }).click();
  const before = await box(page);
  const size = await cropSize(page);
  const y = before.y + before.height / 2;
  const right = before.x + before.width;

  await page.mouse.move(right, y);
  await page.mouse.down();
  await page.mouse.move(right - 10, y);
  await page.waitForTimeout(200);
  const settled = await commits();
  for (let step = 2; step <= 30; step += 1) await page.mouse.move(right - step * 10, y);
  await expect.poll(async () => (await box(page)).width).toBeCloseTo(before.width - 300, 0);
  expect(await commits()).toBe(settled);
  const dragged = await cropSize(page);
  expect(dragged[0] / size[0]).toBeCloseTo((before.width - 300) / before.width, 2);
  expect(dragged[1]).toBe(size[1]);

  await page.mouse.up();
  await expect(page.getByRole("radio", { name: "Free" })).toBeChecked();
  await page.keyboard.press(`${modKey}+z`);
  await expect.poll(() => cropSize(page)).toEqual(size);
  await expect(page.getByRole("radio", { name: "Everything" })).toBeChecked();
});

test("a projection is one undo step, and going back keeps the sharpness", async ({ page }) => {
  await bootPicture(page);
  const flat = await cropSize(page);
  await page.getByRole("radio", { name: "Cylinder" }).click();
  await expect(page.getByRole("radio", { name: "Cylinder" })).toBeChecked();
  await expect.poll(() => cropSize(page)).not.toEqual(flat);
  await page.keyboard.press(`${modKey}+z`);
  await expect(page.getByRole("radio", { name: "Flat" })).toBeChecked();
  await expect.poll(() => cropSize(page)).toEqual(flat);
  await expect(page.getByRole("button", { name: "Undo" })).toBeDisabled();

  await page.keyboard.press(`${modKey}+Shift+z`);
  await expect(page.getByRole("radio", { name: "Cylinder" })).toBeChecked();
});

test("a slider turns the picture and the crop follows", async ({ page }) => {
  await bootPicture(page);
  const size = await cropSize(page);
  const rotate = page.getByRole("slider", { name: "Rotate" });
  await rotate.focus();
  for (let step = 0; step < 20; step += 1) await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("button", { name: "Back to level" })).toBeVisible();
  await expect(page.getByRole("radio", { name: "Everything" })).toBeChecked();
  expect(await cropSize(page)).not.toEqual(size);
  await page.getByRole("button", { name: "Back to level" }).click();
  await expect(page.getByText("Levelled")).toBeVisible();
  await expect.poll(() => cropSize(page)).toEqual(size);
});

test("back to automatic takes every change of the framing back at once", async ({ page }) => {
  await bootPicture(page);
  const size = await cropSize(page);
  const rotate = page.getByRole("slider", { name: "Rotate" });
  await rotate.focus();
  for (let step = 0; step < 20; step += 1) await page.keyboard.press("ArrowRight");
  await page.getByRole("radio", { name: "Clean edges" }).click();
  await expect.poll(() => cropSize(page)).not.toEqual(size);
  const turned = await cropSize(page);
  await page.getByRole("button", { name: "Back to automatic" }).click();
  await expect.poll(() => cropSize(page)).toEqual(size);
  await expect(page.getByRole("radio", { name: "Everything" })).toBeChecked();
  await expect(page.getByText("Levelled")).toBeVisible();
  await page.keyboard.press(`${modKey}+z`);
  await expect.poll(() => cropSize(page)).toEqual(turned);
});

test("a photo that is left out moves the clean crop in the same step", async ({ page }) => {
  await bootPicture(page);
  const all = await cropSize(page);
  await page.getByRole("radio", { name: "Clean edges" }).click();
  await expect.poll(() => cropSize(page)).not.toEqual(all);
  const size = await cropSize(page);
  await page.getByRole("option", { name: /Photo 5/ }).focus();
  await page.keyboard.press("Enter");
  await expect(status(page)).toContainText("5 photos connected, 1 left out");
  await expect.poll(() => cropSize(page)).not.toEqual(size);
  await page.keyboard.press(`${modKey}+z`);
  await expect(status(page)).toContainText("All 6 photos connected");
  await expect.poll(() => cropSize(page)).toEqual(size);
});

test("everything works from the keyboard, and focus comes back", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press("2");
  await expect(page.getByRole("radio", { name: "Photos", exact: true })).toBeChecked();
  await expect(page.getByRole("heading", { name: "Photos", exact: true })).toBeVisible();
  await page.keyboard.press("1");

  const blending = page.getByRole("button", { name: "Blending" });
  await blending.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Back", exact: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(blending).toBeFocused();

  await page.keyboard.press(`${modKey}+e`);
  await expect(page.getByRole("heading", { name: "Export", exact: true })).toBeVisible();
  await page.keyboard.press("Escape");

  const size = await cropSize(page);
  await page.getByRole("button", { name: "Adjust crop on picture" }).click();
  await page.getByRole("button", { name: "Right edge of the crop" }).focus();
  for (let step = 0; step < 5; step += 1) await page.keyboard.press("ArrowLeft");
  await expect(page.getByRole("radio", { name: "Free" })).toBeChecked();
  expect((await cropSize(page))[0]).toBeLessThan(size[0]);

  await page.getByRole("option", { name: /Photo 1/ }).focus();
  await page.keyboard.press("Alt+ArrowRight");
  await expect(page.getByRole("option", { name: /Photo 2, DSC_4120/ })).toBeFocused();
});

test("without WebGL the engine's picture stands in, and everything still acts", async ({
  page,
}) => {
  await page.addInitScript(() => {
    HTMLCanvasElement.prototype.getContext = new Proxy(
      Reflect.get(HTMLCanvasElement.prototype, "getContext"),
      {
        apply: (original, canvas, args: [string]) =>
          args[0].startsWith("webgl") ? null : Reflect.apply(original, canvas, args),
      },
    );
  });
  await bootPicture(page);
  await expect(page.getByTestId("pe-compat-frame")).toHaveAttribute("src", /./);
  const size = await cropSize(page);
  await page.getByRole("radio", { name: "Cylinder" }).click();
  await expect.poll(async () => (await cropSize(page))[0]).toBeGreaterThan(4000);
  expect(await cropSize(page)).not.toEqual(size);
  await page.getByRole("button", { name: "Adjust crop on picture" }).click();
  const before = await box(page);
  await page.mouse.move(before.x + before.width, before.y + before.height / 2);
  await page.mouse.down();
  await page.mouse.move(before.x + before.width - 200, before.y + before.height / 2, { steps: 8 });
  await page.mouse.up();
  await expect(page.getByRole("radio", { name: "Free" })).toBeChecked();
});

test("the panels never show while the window opens", async ({ page }) => {
  await bootPicture(page, "finished");
  await page.addInitScript(() => {
    const seen = window as unknown as { sawPanels: boolean };
    seen.sawPanels = false;
    new MutationObserver(() => {
      if (document.querySelector(".pt-sidebar")) seen.sawPanels = true;
    }).observe(document, { childList: true, subtree: true });
  });
  await page.reload();
  await expect(page.locator(".pw-root button").first()).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { sawPanels: boolean }).sawPanels)).toBe(
    false,
  );
});
