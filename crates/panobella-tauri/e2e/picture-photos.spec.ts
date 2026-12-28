import { expect, type Page, test } from "@playwright/test";
import { bootPicture, modKey } from "./harness";

const card = (page: Page) => page.locator(".pw-problem");
const badge = (page: Page, number: number) =>
  page
    .getByRole("group", { name: "Photos in the picture" })
    .getByRole("button", { name: `Photo ${number}`, exact: true });
const middle = async (page: Page, number: number) => {
  const box = (await badge(page, number).boundingBox())!;
  return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
};
const status = (page: Page) => page.locator(".pw-status");
const slider = (page: Page, name: string) => page.getByRole("textbox", { name, exact: true });

test("a closer search brings a loose photo in, and one undo takes that back", async ({ page }) => {
  await bootPicture(page, "scene=problem");
  await expect(status(page)).toContainText("5 of 6 photos connected");
  await card(page).getByRole("button", { name: "Search photo 4 more closely" }).click();
  await expect(card(page)).toContainText("Searching");
  // The window goes on working meanwhile.
  await expect(page.getByRole("radio", { name: "Photos", exact: true })).toBeEnabled();
  await expect(status(page)).toContainText("All 6 photos connected");
  await expect(card(page)).toHaveCount(0);
  await expect(page.getByRole("radio", { name: "Clean edges" })).toBeChecked();
  await page.getByRole("button", { name: "Undo" }).click();
  await expect(card(page)).toContainText("Photo 4 does not connect");
});

test("a loose photo gets points by hand after a search without a match", async ({ page }) => {
  await bootPicture(page, "scene=problem&reason=blurred");
  await expect(card(page)).toContainText("too blurred");
  await card(page).getByRole("button", { name: "Search photo 4 more closely" }).click();
  await expect(card(page)).toContainText("found only 5 matches, with photo 3");
  await card(page).getByRole("button", { name: "Set matching points by hand" }).click();
  await expect(page.getByRole("radio", { name: "Points", exact: true })).toBeChecked();
  await expect(
    page.getByRole("heading", { name: /^Photos \d+ and 4$|^Photos 4 and \d+$/ }),
  ).toBeVisible();
});

test("a loose photo can be left out, and Export says so", async ({ page }) => {
  await bootPicture(page, "scene=problem");
  await card(page).getByRole("button", { name: "Leave photo 4 out" }).click();
  await expect(card(page)).toHaveCount(0);
  await expect(status(page)).toContainText("5 photos connected, 1 left out");
  await page.keyboard.press(`${modKey}+e`);
  await expect(page.locator(".pw-column-head")).toContainText("5 of 6 photos");
});

test("a failed alignment gives its reason on the card", async ({ page }) => {
  await bootPicture(page, "scene=loose&fail=1");
  await page.getByRole("button", { name: "Line up" }).click();
  await expect(card(page)).toContainText("no two of them share enough details");
  await page.keyboard.press("4");
  await status(page)
    .getByRole("button", { name: /could not be lined up/ })
    .click();
  await expect(card(page)).toBeFocused();
});

test("dragging a selected photo moves it with the pointer, without React", async ({ page }) => {
  await page.addInitScript(() => {
    const counter = window as unknown as Record<string, unknown>;
    counter.commits = 0;
    counter.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
      renderers: new Map(),
      supportsFiber: true,
      inject: () => 1,
      onCommitFiberRoot: () => {
        counter.commits = Number(counter.commits) + 1;
      },
      onPostCommitFiberRoot: () => {},
      onCommitFiberUnmount: () => {},
      checkDCE: () => {},
    };
  });
  const commits = () => page.evaluate(() => (window as unknown as { commits: number }).commits);
  await bootPicture(page);
  await page.keyboard.press("2");
  // The view moves out to the whole picture first.
  await page.waitForTimeout(800);
  const start = await middle(page, 2);
  // Beside the number, on the photo itself.
  await page.mouse.click(start.x, start.y - 30);
  await expect(page.getByRole("heading", { name: "Photo 2", exact: true })).toBeVisible();
  const before = await slider(page, "Turn").inputValue();

  await page.mouse.move(start.x, start.y - 30);
  await page.mouse.down();
  await page.mouse.move(start.x + 10, start.y - 30);
  const quiet = await commits();
  for (let step = 1; step <= 20; step += 1) {
    await page.mouse.move(start.x + 10 + step * 3, start.y - 30 - step);
  }
  // The number is not where the photo was grabbed, so it moves almost as far.
  const off = async () => {
    const now = await middle(page, 2);
    return Math.hypot(now.x - start.x - 70, now.y - start.y + 20);
  };
  await expect.poll(off).toBeLessThan(6);
  await expect(slider(page, "Turn")).not.toHaveValue(before);
  expect(await commits()).toBe(quiet);
  await page.mouse.up();

  await page.getByRole("button", { name: "Undo" }).click();
  await expect(slider(page, "Turn")).toHaveValue(before);
  await expect(page.getByRole("button", { name: "Undo" })).toBeDisabled();
});

test("photos are selected and moved from the keyboard", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press("2");
  await badge(page, 2).focus();
  await page.keyboard.press("Enter");
  await expect(badge(page, 2)).toHaveAttribute("aria-pressed", "true");
  const turn = await slider(page, "Turn").inputValue();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await expect(slider(page, "Turn")).not.toHaveValue(turn);
  await expect(page.getByRole("button", { name: "Undo" })).toBeEnabled();
  await badge(page, 3).focus();
  await page.keyboard.press("Shift+Enter");
  await expect(page.getByRole("heading", { name: "2 photos selected" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { name: "Photos", exact: true })).toBeVisible();

  await page.keyboard.press("Enter");
  await expect(badge(page, 3)).toHaveAttribute("aria-pressed", "true");
  await page.keyboard.press("Delete");
  await expect(page.locator(".pw-count")).toHaveText("5 photos");
});

test("the table edits several photos at once and gives the focus back", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press("2");
  await page.getByRole("button", { name: "Table of all photos" }).click();
  await expect(page.getByRole("searchbox", { name: "Find photos" })).toBeFocused();
  await page.getByRole("checkbox", { name: "Select photo 1" }).click();
  await page.getByRole("checkbox", { name: "Select photo 3" }).click();
  await page.getByRole("textbox", { name: "Exposure, Photo 3" }).fill("0.5");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("textbox", { name: "Exposure, Photo 1" })).toHaveValue("0.5");
  await expect(page.getByRole("textbox", { name: "Exposure, Photo 2" })).toHaveValue("");
  await page.keyboard.press("Tab");
  await page.getByRole("button", { name: "Close the table" }).click();
  await expect(page.getByRole("button", { name: "Table of all photos" })).toBeFocused();
});

test("closing the photo chooser does nothing", async ({ page }) => {
  await bootPicture(page, "scene=start");
  await page.evaluate(() => window.__PANOBELLA_MOCK_DIALOGS__!.setNextOpen(null));
  await page.getByRole("button", { name: "Choose photos" }).click();
  await expect
    .poll(() => page.evaluate(() => window.__PANOBELLA_MOCK_DIALOGS__!.calls.length))
    .toBe(1);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});
