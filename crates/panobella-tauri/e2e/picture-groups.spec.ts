import { expect, type Page, test } from "@playwright/test";
import { bootPicture, countCommits } from "./harness";

const column = (page: Page) => page.getByRole("complementary", { name: "Settings" });
const undo = (page: Page) => page.getByRole("button", { name: "Undo" });

test("a temperature shows while it is dragged and goes back in one step", async ({ page }) => {
  const commits = await countCommits(page);
  await bootPicture(page, "view=colour");
  await expect(column(page).getByRole("heading", { name: "Automatic" })).toBeVisible();
  await page.getByRole("radio", { name: "By temperature" }).click();
  await expect(column(page).getByRole("heading", { name: "Changed by you" })).toBeVisible();

  const processed = page.getByTestId("pe-processed-frame");
  const slider = page.getByRole("slider", { name: "Temperature" });
  const before = (await slider.boundingBox())!;
  const thumb = before.x + before.width * 0.36;
  // The engine frame has to be there before the first live colour.
  await page.waitForTimeout(1500);
  const start = await commits();
  await page.mouse.move(thumb, before.y + before.height / 2);
  await page.mouse.down();
  await page.mouse.move(thumb + 90, before.y + before.height / 2, { steps: 10 });
  await expect(processed).toHaveCSS("opacity", "1");
  expect((await commits()) - start).toBeLessThan(4);
  await page.mouse.up();
  await expect(page.getByRole("textbox", { name: "Temperature" })).not.toHaveValue(/^5.?500/);
  // Nothing in the column has moved.
  expect((await slider.boundingBox())!.y).toBe(before.y);

  await page.getByRole("button", { name: "Back to automatic" }).click();
  await expect(column(page).getByRole("heading", { name: "Automatic" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Back", exact: true })).toBeFocused();
  await undo(page).click();
  await expect(column(page).getByRole("heading", { name: "Changed by you" })).toBeVisible();
});

test("a grey is picked with the keyboard; Escape puts the tool away first", async ({ page }) => {
  await bootPicture(page, "view=colour");
  const pick = page.getByRole("button", { name: "Pick a grey" });
  await expect(pick).toBeEnabled();
  await pick.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("pick-layer")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("pick-layer")).toHaveCount(0);
  await expect(column(page)).toContainText("Colour and tone");

  await pick.press("Enter");
  const ring = page.getByRole("button", { name: "Place in the panorama" });
  await ring.focus();
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("radio", { name: "By temperature" })).toBeChecked();
  await expect(page.getByTestId("pick-layer")).toHaveCount(0);
});

test("notes are set, changed and deleted over the picture", async ({ page }) => {
  await bootPicture(page);
  const view = page.getByRole("button", { name: "View", exact: true });
  await view.click();
  await page.getByLabel("Notes").click();
  const layer = page.getByTestId("notes-layer");
  const box = (await layer.boundingBox())!;
  await page.mouse.click(box.x + box.width * 0.4, box.y + box.height * 0.5);
  await page.keyboard.type("Remove the wire");
  await page.keyboard.press("Enter");
  const note = page.getByRole("button", { name: "Note 1: Remove the wire" });
  await expect(note).toBeVisible();
  const place = (await note.boundingBox())!;
  expect(Math.abs(place.x - (box.x + box.width * 0.4))).toBeLessThan(3);
  await note.click();
  await page.getByRole("button", { name: "Delete" }).click();
  await expect(note).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(layer).toHaveCount(0);
});

test("a hidden photo is only hidden here", async ({ page }) => {
  await bootPicture(page);
  await page.locator(".pw-tile").nth(1).hover();
  await page.getByRole("button", { name: "Hide for now: photo 2" }).click();
  await expect(undo(page)).toBeDisabled();
  await expect(page.locator(".pw-thumb").nth(1)).toHaveAttribute("data-hidden", "");
  await page.getByRole("button", { name: "View", exact: true }).click();
  await page.getByRole("button", { name: "Show hidden photos (1)" }).click();
  await expect(page.locator(".pw-thumb[data-hidden]")).toHaveCount(0);
});

test("the rare tools of alignment and lens open in a dialog", async ({ page }) => {
  for (const [view, button, title] of [
    ["alignment", "Areas at their own distance…", "Areas at their own distance"],
    ["alignment", "Camera rig and stereo…", "Camera rig and stereo"],
    ["lens", "Profiles and measuring…", "Lens profiles and measuring"],
  ]) {
    await bootPicture(page, `view=${view}`);
    if (view === "alignment") await page.locator(".pw-more > summary").click();
    await page.getByRole("button", { name: button }).click();
    await expect(page.getByRole("dialog", { name: title })).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(column(page)).toBeVisible();
  }
});
