import { expect, type Locator, type Page, test } from "@playwright/test";
import { bootPicture, countCommits, modKey } from "./harness";

/** The Points mode of the Picture window. Pairs 1-4 and 2-4 of the painted
 * photo set have five points that are far off. */

const column = (page: Page) => page.getByRole("complementary", { name: "Settings" });
const side = (page: Page, number: 0 | 1) => page.locator(".pw-pairstage").nth(number);
const rows = (page: Page) => column(page).getByRole("list", { name: "Points" }).locator("li");

async function openPoints(page: Page): Promise<void> {
  await bootPicture(page, "view=points");
  await expect(page.getByText("5 of 774 points are more than 5 px off.")).toBeVisible();
  await expect(page.locator(".pw-linkstop")).toBeAttached();
}
async function openPair(page: Page, name: RegExp): Promise<void> {
  await page.getByRole("button", { name }).click();
  await expect(page.locator(".pw-pair-view[data-ready]")).toBeVisible();
  // Partners are only found in the sharp pictures.
  await expect(page.locator(".pw-pairstage[data-sharp]")).toHaveCount(2);
}
/** A place on a photo, in shares of the visible part. */
async function spot(stage: Locator, x: number, y: number): Promise<[number, number]> {
  const box = (await stage.boundingBox())!;
  return [box.x + box.width * x, box.y + box.height * y];
}

test("three clicks remove the bad points and line the photos up without them", async ({ page }) => {
  await bootPicture(page);
  await page.getByRole("radio", { name: "Points" }).click();
  await column(page)
    .getByRole("button", { name: /^2 – 4/ })
    .click();
  await column(page).getByRole("button", { name: "Remove 2 and align again" }).click();
  await expect(
    page.getByRole("status").filter({ hasText: "All 6 photos connected" }),
  ).toBeVisible();
  await expect(column(page).getByRole("heading", { name: "Photos 2 and 4" })).toBeVisible();
  await expect(rows(page)).toHaveCount(41);
  await expect(column(page).getByText("They pull the two photos apart.")).toHaveCount(0);

  // The rest goes at once, and the keyboard stays in the column.
  await page.keyboard.press("Escape");
  await column(page).getByRole("button", { name: "Remove 3 and align again" }).click();
  await expect(column(page).getByText("No point stands out.")).toBeVisible();
  await expect(column(page).getByRole("button", { name: /^All points/ })).toContainText("769");
});

test("one undo brings the points and the positions back", async ({ page }) => {
  await openPoints(page);
  await column(page).getByRole("button", { name: "Remove 5 and align again" }).click();
  await expect(column(page).getByText("No point stands out.")).toBeVisible();
  await page.keyboard.press(`${modKey}+z`);
  await expect(page.getByText("5 of 774 points are more than 5 px off.")).toBeVisible();
  await expect(page.getByText("All 6 photos connected")).toBeVisible();
  await expect(page.getByRole("button", { name: "Undo" })).toBeDisabled();
});

test("a click on a line opens its photos, a drag moves the picture", async ({ page }) => {
  await openPoints(page);
  const place = await page.evaluate(() => {
    const box = document.querySelector(".pw-linkstop")!.getBoundingClientRect();
    return [box.x + box.width / 2, box.y + box.height / 2] as const;
  });
  await page.mouse.move(...place);
  await page.mouse.down();
  await page.mouse.move(place[0] + 60, place[1] + 20, { steps: 4 });
  await page.mouse.up();
  await expect(page.getByTestId("pair-view")).toHaveCount(0);
  await expect
    .poll(async () => (await page.locator(".pw-linkstop").boundingBox())!.x + 10)
    .toBeGreaterThan(0);
  const now = (await page.locator(".pw-linkstop").boundingBox())!;
  await page.mouse.click(now.x + now.width / 2, now.y + now.height / 2);
  await expect(page.getByRole("heading", { name: "Photos 2 and 4" })).toBeVisible();
});

test("a click sets a point in both photos, a drag moves it, Delete removes it", async ({
  page,
}) => {
  await openPoints(page);
  await openPair(page, /^4 – 5/);
  await expect(rows(page)).toHaveCount(113);
  await page.mouse.click(...(await spot(side(page, 0), 0.57, 0.8)));
  await expect(rows(page)).toHaveCount(114);
  const chosen = column(page).locator('[aria-current="true"]');
  await expect(chosen).toContainText("114");
  await expect(chosen).toBeInViewport();
  // `innerText` is empty in WebKit while `content-visibility` skips the row.
  // The partner was found where the photos show the same detail.
  await expect
    .poll(async () => parseFloat((await chosen.locator("em").textContent())!))
    .toBeLessThan(6);

  await page.mouse.move(...(await spot(side(page, 0), 0.57, 0.8)));
  await page.mouse.down();
  await page.mouse.move(...(await spot(side(page, 0), 0.62, 0.86)), { steps: 6 });
  await page.mouse.up();
  await expect
    .poll(async () => parseFloat((await chosen.locator("em").textContent())!))
    .toBeGreaterThan(20);
  await expect(rows(page)).toHaveCount(114);
  // Moving is one step.
  await page.keyboard.press(`${modKey}+z`);
  await page.keyboard.press(`${modKey}+Shift+z`);
  await expect(rows(page)).toHaveCount(114);

  await page.mouse.click(...(await spot(side(page, 0), 0.62, 0.86)));
  await page.keyboard.press("Delete");
  await expect(rows(page)).toHaveCount(113);
  await expect(page.locator(".pw-thumb")).toHaveCount(6);
});

test("without a sure partner the second photo asks for its half", async ({ page }) => {
  await openPoints(page);
  await openPair(page, /^4 – 5/);
  await page.getByText("Options").click();
  await page.getByRole("checkbox", { name: "Find the same detail in the other photo" }).uncheck();
  await page.mouse.click(...(await spot(side(page, 0), 0.57, 0.8)));
  await expect(page.getByText("Now click the same detail in photo 5.")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByText("Now click the same detail in photo 5.")).toHaveCount(0);
  await expect(page.getByTestId("pair-view")).toBeVisible();

  await page.mouse.click(...(await spot(side(page, 0), 0.57, 0.8)));
  // The cursor waits at the likely place.
  await page.keyboard.press("Enter");
  await expect(rows(page)).toHaveCount(114);
});

test("the keyboard alone reaches lines, points and the table", async ({ page }) => {
  await openPoints(page);
  const line = page.locator(".pw-linkstop");
  await line.focus();
  await expect(line).toHaveAccessibleName(/^Photos 2 and 4, 43 points/);
  await page.keyboard.press("ArrowRight");
  await expect(line).toHaveAccessibleName(/^Photos 1 and 4/);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Back" })).toBeFocused();

  await rows(page).first().getByRole("button").first().focus();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Delete");
  await expect(rows(page)).toHaveCount(97);
  await expect(rows(page).nth(1).getByRole("button").first()).toBeFocused();

  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(page.locator(".pw-linkstop")).toBeFocused();
  await expect(page.locator(".pw-linkstop")).toHaveAccessibleName(/^Photos 1 and 4/);

  await page.getByRole("button", { name: /^All points/ }).press("Enter");
  const table = page.getByRole("grid", { name: "All points" });
  await table.focus();
  await page.keyboard.press("Shift+ArrowDown");
  await page.keyboard.press("Delete");
  await expect(page.getByRole("button", { name: /^All points/ })).toContainText("771");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("pair-view")).toBeVisible();
});

test("moving the pointer and the photos updates nothing in React", async ({ page }) => {
  const commits = await countCommits(page);
  await openPoints(page);
  const stage = (await page.getByTestId("points-layer").boundingBox())!;
  const sweep = async (box: { x: number; y: number; width: number; height: number }) => {
    for (let i = 0; i <= 20; i += 1) {
      await page.mouse.move(box.x + (box.width * (i + 2)) / 24, box.y + (box.height * i) / 24);
    }
  };
  await page.waitForTimeout(500);
  let before = await commits();
  await sweep(stage);
  expect(await commits()).toBe(before);

  await openPair(page, /^2 – 4/);
  await page.waitForTimeout(500);
  const photo = (await side(page, 0).boundingBox())!;
  before = await commits();
  await sweep(photo);
  await page.mouse.wheel(0, -30);
  await page.mouse.wheel(20, 10);
  expect(await commits()).toBe(before);
});
