import { expect, test } from "@playwright/test";
import { bootPicture, modKey } from "./harness";

// What the Picture window shares with the rest of the app: commands, help,
// preferences and theme. The panels have their own specs.

test("F1 opens the page about the main window", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press("F1");
  await expect(page.getByRole("dialog", { name: "Help: The main window" })).toBeVisible();
});

test("the command palette changes the mode", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press(`${modKey}+k`);
  await page.getByRole("dialog", { name: "Command palette" }).locator("input").fill("Go: Seams");
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("picture-window")).toContainText("Click a person or thing");
});

test("Preferences offers the old panels", async ({ page }) => {
  await bootPicture(page);
  await page.keyboard.press(`${modKey}+,`);
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Main window").selectOption("panels");
  await dialog.getByRole("button", { name: "OK" }).click();
  await expect(page.getByTestId("picture-window")).toHaveCount(0);
});
