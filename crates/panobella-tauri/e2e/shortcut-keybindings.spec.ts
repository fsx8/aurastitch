import { expect, test } from "@playwright/test";
import { boot, modKey } from "./harness";

test("default keymap navigates panels (Mod+2 / Mod+3 / Mod+7)", async ({ page }) => {
  await boot(page, "project_assistant");
  await expect(page.getByRole("heading", { level: 1, name: "Project Assistant" })).toBeVisible();

  // Go: Source Images (Mod+2)
  await page.keyboard.press(`${modKey}+2`);
  await expect(page.getByRole("heading", { level: 1, name: "Source Images" })).toBeVisible();

  // Go: Lens Settings (Mod+3)
  await page.keyboard.press(`${modKey}+3`);
  await expect(page.getByRole("heading", { level: 1, name: "Lens Settings" })).toBeVisible();

  // Go: Create Panorama (Mod+7)
  await page.keyboard.press(`${modKey}+7`);
  await expect(page.getByRole("heading", { level: 1, name: "Create Panorama" })).toBeVisible();
});

test("palette default binding opens the command palette from the keymap", async ({ page }) => {
  await boot(page, "source_images");
  // app.command_palette defaults to Mod+K (see src/commands/builtin.ts).
  await page.keyboard.press(`${modKey}+K`);
  await expect(page.getByRole("dialog", { name: "Command palette" })).toBeVisible();
});
