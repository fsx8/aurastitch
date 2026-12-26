import { expect, test } from "@playwright/test";
import { BOOT_TIMEOUT_MS, boot, mockUrl } from "./harness";

test.describe("tab navigation via URL parameter", () => {
  // The `?tab=` parameter goes through the normalizeUiTabId shim:
  // older ids map onto the panel list — masking lands on the Mask
  // panel, editor on Exposure (which hosts the
  // interim editor canvas host off Preview), export on Create Panorama. The
  // h1 shows the active panel's label.
  const urlCases: Array<[tab: string, panel: string]> = [
    ["assistant", "Project Assistant"],
    ["source_images", "Source Images"],
    ["lens_profiles", "Lens Settings"],
    ["editor", "Exposure"],
    ["masking", "Mask"],
    ["retouch", "Image Parameters"],
    ["photometric", "Exposure"],
    ["export", "Create Panorama"],
    ["cp_table", "Control Points"],
    ["batch_stitcher", "Batch Stitcher"],
  ];

  for (const [tab, panel] of urlCases) {
    test(`tab=${tab} lands on the ${panel} panel`, async ({ page }) => {
      await page.goto(mockUrl(tab));
      // First paint only: the h1 renders after the mocked project state
      // arrives, which under parallel webkit load can outlast the default 5s
      // expect window (boot() carries the same timeout for the same reason).
      await expect(page.getByRole("heading", { level: 1, name: panel })).toBeVisible({
        timeout: BOOT_TIMEOUT_MS,
      });
    });
  }
});

test.describe("tab navigation via in-app controls", () => {
  test("sidebar items switch panels", async ({ page }) => {
    await boot(page, "source_images");
    await expect(page.getByRole("heading", { level: 1, name: "Source Images" })).toBeVisible();

    await page.getByRole("button", { name: "Open Project Assistant panel" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Project Assistant" })).toBeVisible();

    await page.getByRole("button", { name: "Open Source Images panel" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Source Images" })).toBeVisible();

    await page.getByRole("button", { name: "Open Preview panel" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Preview" })).toBeVisible();

    await page.getByRole("button", { name: "Open Create Panorama panel" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Create Panorama" })).toBeVisible();
  });

  test("the open panel is marked active in the sidebar", async ({ page }) => {
    await boot(page, "source_images");
    const active = page.locator('.pt-sidebar-item-active[data-panel-id="source_images"]');
    await expect(active).toBeVisible();
  });

  test("the bottom-left chevron collapses the sidebar and «» re-opens it", async ({ page }) => {
    await boot(page, "source_images");

    const nav = page.getByRole("navigation", { name: "Panels" });
    await expect(nav).toBeVisible();

    // « at the sidebar's bottom-left collapses it.
    const collapse = page.getByRole("button", { name: "Hide sidebar" });
    await expect(collapse).toBeVisible();
    await expect(collapse).toContainText("«");
    await collapse.click();
    await expect(nav).toBeHidden();

    // The slim strip's » re-opens it.
    const reopen = page.getByRole("button", { name: "Show sidebar" });
    await expect(reopen).toBeVisible();
    await reopen.click();
    await expect(nav).toBeVisible();
    await expect(page.getByRole("button", { name: "Hide sidebar" })).toBeVisible();
  });
});
