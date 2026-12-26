import { expect, test } from "@playwright/test";
import { boot, mockUrl } from "./harness";

type ProfileGlobals = {
  scenario: string;
  selectedTab: string;
  imageCount: number;
  jobCount: number;
};

test.describe("app boot under browser-mock", () => {
  test("shell renders its chrome (toolbar, static sidebar, radio)", async ({ page }) => {
    await boot(page, "source_images");

    // Static 13-panel sidebar in a fixed order (the Mask
    // panel sits between Crop and Image Parameters).
    const nav = page.getByRole("navigation", { name: "Panels" });
    await expect(nav).toBeVisible();
    const labels = [
      "Project Assistant",
      "Source Images",
      "Lens Settings",
      "Crop",
      "Mask",
      "Image Parameters",
      "Control Points",
      "Optimizer",
      "Exposure",
      "Project Settings",
      "Preview",
      "Metadata",
      "Create Panorama",
    ];
    const rendered = await nav.locator("button.pt-sidebar-item").allTextContents();
    expect(rendered).toEqual(labels);

    // Compact toolbar row with the ground-truth icon order.
    const toolbar = page.getByLabel("New Project");
    await expect(toolbar).toBeVisible();
    for (const label of [
      "Open Project...",
      "Save Project",
      "Undo",
      "Redo",
      "Project Settings",
      "Zoom In",
      "Zoom Out",
      "Panorama Editor",
      "Help for current workspace",
    ]) {
      await expect(page.getByRole("button", { name: label, exact: true })).toBeVisible();
    }

    // Simple/Advanced radio at the bottom of the sidebar, with the
    // bottom-left collapse chevron.
    await expect(page.getByRole("radio", { name: "Switch to Simple mode" })).toBeVisible();
    await expect(page.getByRole("radio", { name: "Switch to Advanced mode" })).toBeVisible();
    const collapse = page.getByRole("button", { name: "Hide sidebar" });
    await expect(collapse).toBeVisible();
    await expect(collapse).toContainText("«");

    // The active panel's header is the boot target (tab=source_images).
    await expect(page.getByRole("heading", { level: 1, name: "Source Images" })).toBeVisible();
  });

  test("mock profile installs the synthetic 180-image project", async ({ page }) => {
    await page.goto(mockUrl("source_images"));
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();

    const profile = await page.evaluate(
      () =>
        (window as unknown as { __AURASTITCH_PROFILE__?: ProfileGlobals })
          .__AURASTITCH_PROFILE__ ?? null
    );
    expect(profile).not.toBeNull();
    expect(profile!.scenario).toBe("large-project");
    expect(profile!.imageCount).toBe(180);
  });
});
