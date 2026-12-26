import { expect, test, type Page } from "@playwright/test";
import { boot, formatMod } from "./harness";

/** Open the Tools ▸ AuraStitch ▸ Keyboard Shortcuts dialog via the in-window menu. */
async function openShortcutsDialog(page: Page) {
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  const aurastitch = page.getByRole("button", { name: "AuraStitch", exact: true });
  await aurastitch.hover();
  await page.getByRole("button", { name: "Keyboard Shortcuts..." }).click();
  return page.getByRole("dialog", { name: "Keyboard shortcuts" });
}

test("shortcuts dialog opens from the AuraStitch tools menu", async ({ page }) => {
  await boot(page, "source_images");

  const dialog = await openShortcutsDialog(page);
  await expect(dialog).toBeVisible();
  await expect(page.getByRole("button", { name: "Reset all shortcuts" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Close shortcuts dialog" })).toBeVisible();
});

test("shortcuts dialog search filters the command table", async ({ page }) => {
  await boot(page, "source_images");
  await openShortcutsDialog(page);

  await page.getByRole("textbox", { name: "Shortcuts search" }).fill("command palette");
  const paletteRow = page.getByRole("row", { name: /Command Palette/ });
  await expect(paletteRow).toBeVisible();
  // The default Mod+K binding renders platform-correct (Cmd+K / Ctrl+K);
  // its unbind button is the accessible handle for the chip.
  await expect(
    paletteRow.getByRole("button", {
      name: `Unbind ${formatMod("Mod+K")} from Command Palette`,
    }),
  ).toBeVisible();

  await page.getByRole("textbox", { name: "Shortcuts search" }).fill("definitely-nothing");
  await expect(page.getByRole("row", { name: /Command Palette/ })).toBeHidden();
});

test("shortcuts dialog closes without losing the panel", async ({ page }) => {
  await boot(page, "source_images");
  await openShortcutsDialog(page);

  const dialog = page.getByRole("dialog", { name: "Keyboard shortcuts" });
  await expect(dialog).toBeVisible();
  await page.getByRole("button", { name: "Close shortcuts dialog" }).click();
  await expect(dialog).toBeHidden();

  await expect(page.getByRole("heading", { level: 1, name: "Source Images" })).toBeVisible();
});
