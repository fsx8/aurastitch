import { expect, type Page, test } from "@playwright/test";
import { bootPicture, countCommits, modKey } from "./harness";

const spots = (page: Page) => page.getByTestId("seam-layer");
const chooser = (page: Page) => page.getByRole("dialog", { name: "Take this spot from" });
const undo = (page: Page) => page.getByRole("button", { name: "Undo" });
const automatic = (page: Page) => page.getByText("None. The seams were placed automatically.");
/** The red person in the right half of the picture. */
const PERSON = [0.76, 0.49];

async function open(page: Page, query = "") {
  await bootPicture(page, `view=seams&${query}`);
  await expect(spots(page)).toBeVisible();
  await expect(page.locator(".pw-seamlines g:not([data-marks]) path").first()).toHaveAttribute(
    "d",
    /M/,
  );
}
async function at(page: Page, [u, v]: number[]): Promise<[number, number]> {
  const box = (await spots(page).boundingBox())!;
  return [box.x + box.width * u, box.y + box.height * v];
}

test("a person is taken from another photo, and one undo takes that back", async ({ page }) => {
  await open(page);
  await page.mouse.click(...(await at(page, PERSON)));
  const now = chooser(page).locator("[aria-current]");
  await expect(now).toHaveCount(1);
  const other = chooser(page).locator(".pw-choices button:not([aria-current])").first();
  const name = (await other.innerText()).trim();
  // The new photo shows at once, until the engine has drawn it. Noted in the
  // page, because a slow machine looks too late.
  const patched = await page.evaluateHandle(() => {
    const seen = { most: 0 };
    new MutationObserver(() => {
      seen.most = Math.max(seen.most, document.querySelectorAll(".pw-patches canvas").length);
    }).observe(document, { childList: true, subtree: true });
    return seen;
  });
  await other.click();
  await expect(chooser(page)).toHaveCount(0);
  await expect.poll(() => patched.evaluate(({ most }) => most)).toBe(1);
  await expect(automatic(page)).toHaveCount(0);
  await expect(page.locator(".pw-patches canvas")).toHaveCount(0, { timeout: 15_000 });

  await page.mouse.click(...(await at(page, PERSON)));
  await expect(now).toHaveText(`${name}, now`);
  await page.keyboard.press("Escape");
  await expect(chooser(page)).toHaveCount(0);

  await undo(page).click();
  await expect(automatic(page)).toBeVisible();
  await expect(undo(page)).toBeDisabled();
});

test("the same with the keyboard alone", async ({ page }) => {
  await open(page);
  await page.getByRole("radio", { name: "Seams & Masks", exact: true }).focus();
  const ring = page.getByRole("button", { name: "Spot in the panorama" });
  for (let i = 0; i < 12; i += 1) {
    if (await ring.evaluate((element) => element === document.activeElement)) break;
    await page.keyboard.press("Tab");
  }
  await expect(ring).toBeFocused();
  for (let i = 0; i < 26; i += 1) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  const other = chooser(page).locator(".pw-choices button:not([aria-current])").first();
  await expect(other).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(chooser(page)).toHaveCount(0);
  await expect(ring).toBeFocused();
  await expect(automatic(page)).toHaveCount(0);

  // A larger area: hold Space and go on with the arrows.
  await page.keyboard.down("Space");
  for (let i = 0; i < 8; i += 1) await page.keyboard.press("ArrowUp");
  await page.keyboard.up("Space");
  await expect(chooser(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(ring).toBeFocused();

  await page.keyboard.press(`${modKey}+z`);
  await expect(automatic(page)).toBeVisible();
  await expect(undo(page)).toBeDisabled();
});

test("painting follows the pointer without React", async ({ page }) => {
  const commits = await countCommits(page);
  await open(page);
  const [x, y] = await at(page, [0.3, 0.55]);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + 10, y);
  await page.waitForTimeout(200);
  const settled = await commits();
  for (let step = 2; step <= 30; step += 1) await page.mouse.move(x + step * 8, y);
  await expect(page.locator(".pw-area")).toHaveAttribute("d", /L/);
  expect(await commits()).toBe(settled);
  await page.mouse.up();
  await expect(chooser(page)).toBeVisible();
});

test("without seams one button turns them on, and the choice goes on", async ({ page }) => {
  await bootPicture(page, "view=seams&seams=off");
  await expect(spots(page)).toBeVisible();
  await page.mouse.click(...(await at(page, PERSON)));
  await chooser(page).getByRole("button", { name: "Turn on seams" }).click();
  await expect(
    chooser(page)
      .getByRole("button", { name: /^Photo \d/ })
      .first(),
  ).toBeVisible();
  await expect(page.getByRole("radio", { name: "Best seams" })).toBeChecked();
});
