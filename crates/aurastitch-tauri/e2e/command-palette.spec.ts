import { expect, test } from "@playwright/test";
import { boot, modKey } from "./harness";

async function openPalette(page: import("@playwright/test").Page) {
  await page.keyboard.press(`${modKey}+K`);
  const palette = page.getByRole("dialog", { name: "Command palette" });
  await expect(palette).toBeVisible();
  return palette;
}

test.describe("command palette", () => {
  test("opens with Mod+K and closes with Escape", async ({ page }) => {
    await boot(page, "source_images");

    const palette = await openPalette(page);
    await expect(
      page.getByRole("textbox", { name: "Command search" })
    ).toBeFocused();
    await expect(page.getByRole("listbox", { name: "Commands" })).toBeVisible();

    await page.keyboard.press("Escape");
    await expect(palette).toBeHidden();
  });

  test("filters the command list and reports empty results", async ({ page }) => {
    await boot(page, "source_images");
    await openPalette(page);

    const search = page.getByRole("textbox", { name: "Command search" });
    await search.fill("definitely-no-such-command");
    await expect(page.getByText("(no matches)")).toBeVisible();

    await search.fill("go: source images");
    await expect(page.getByRole("option", { name: /Go: Source Images/ })).toBeVisible();
    await expect(page.getByText("(no matches)")).toBeHidden();
  });

  test("runs the selected command with Enter", async ({ page }) => {
    await boot(page, "source_images");
    await openPalette(page);

    await page.getByRole("textbox", { name: "Command search" }).fill("go: create panorama");
    const option = page.getByRole("option", { name: /Go: Create Panorama/ });
    await expect(option).toHaveAttribute("aria-selected", "true");
    await page.keyboard.press("Enter");

    // Running "Go: Create Panorama" navigates to the panel and closes the palette.
    await expect(page.getByRole("dialog", { name: "Command palette" })).toBeHidden();
    await expect(page.getByRole("heading", { level: 1, name: "Create Panorama" })).toBeVisible();
  });

  test("runs a command by clicking its option", async ({ page }) => {
    await boot(page, "source_images");
    await openPalette(page);

    await page.getByRole("textbox", { name: "Command search" }).fill("go: project assistant");
    await page.getByRole("option", { name: /Go: Project Assistant/ }).click();

    await expect(page.getByRole("dialog", { name: "Command palette" })).toBeHidden();
    await expect(page.getByRole("heading", { level: 1, name: "Project Assistant" })).toBeVisible();
  });
});
