import { expect, test } from "@playwright/test";
import { boot } from "./harness";

// These specs drive the dangerous flows through the browser-mock runtime and
// assert real UI state changes (dialog chrome is covered by the
// shell-screenshots baselines).

async function openToolsDialog(page: import("@playwright/test").Page, item: string) {
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  // The AuraStitch submenu opens on HOVER (mouseenter) and the row's click
  // handler TOGGLES it — playwright's pointer teleport fires mouseenter
  // before a click would close it again, so hover (no click) is the stable
  // opener.
  await page.getByRole("button", { name: "AuraStitch", exact: true }).hover();
  await page.getByRole("button", { name: item, exact: true }).click();
}

test("hooks: enabling requires risk acknowledgement and the synthetic test lists hooks", async ({
  page,
}) => {
  await boot(page, "source_images");
  await openToolsDialog(page, "Hooks");

  const dialog = page.getByRole("dialog", { name: "Hooks" });
  await expect(dialog).toBeVisible();

  // Runtime status renders from hooks_status.
  await expect(dialog.getByText(/Runtime/)).toContainText(/enabled|disabled/);

  const enable = dialog.getByRole("checkbox", { name: "Enable hook execution" });
  const acknowledge = dialog.getByRole("checkbox", {
    name: "I understand hooks run external commands",
  });
  if (!(await acknowledge.isEnabled())) {
    await enable.check();
  }
  // The risk acknowledgement gates on the enable toggle (twice-opt-in).
  await expect(acknowledge).toBeEnabled();
  await acknowledge.check();

  // Synthetic test: the mock's preview returns two enabled hooks; the panel
  // renders the preview response as JSON, so assert the seeded hooks appear.
  await dialog.getByRole("button", { name: "Preview test" }).click();
  const previewJson = dialog.getByText(/"hooks"/);
  await expect(previewJson).toBeVisible();
  await expect(previewJson).toContainText("preflight");
  await expect(previewJson).toContainText("echo preflight");
  await expect(previewJson).toContainText("archive");
});

test("cache: stats render, prune and repair report results", async ({ page }) => {
  await boot(page, "source_images");
  await openToolsDialog(page, "Cache");

  const dialog = page.getByRole("dialog", { name: "Cache" });
  await expect(dialog).toBeVisible();
  // Stats render on demand (Refresh cache invokes cache_stats; the mock
  // reports 2 GiB by namespace).
  await dialog.getByRole("button", { name: "Refresh cache" }).click();
  await expect(dialog.getByText(/Cache:/)).toContainText(/MB/);
  await expect(dialog.getByText(/Dir:/)).toBeVisible();

  await dialog.getByRole("button", { name: "Prune to max" }).click();
  await expect(dialog.getByText(/Cache:/)).toContainText(/MB/);
  await dialog.getByRole("button", { name: "Repair cache" }).click();
  // The repair response updates the last-check line (corrupt=0 in the mock).
  await expect(dialog.getByText(/Last check:/)).toContainText("corrupt=0");
});

test("external tools: seeded editors and preset render; dry run executes", async ({
  page,
}) => {
  await boot(page, "source_images");
  await openToolsDialog(page, "External Tools");

  const dialog = page.getByRole("dialog", { name: "External Tools" });
  await expect(dialog).toBeVisible();
  // external_tools_get_config seeds two editors + one preset; the preset
  // select is the combobox carrying the seeded option text.
  const presetSelect = dialog
    .getByRole("combobox")
    .filter({ hasText: /Layers Review/ })
    .first();
  await expect(presetSelect).toBeVisible();
  await expect(presetSelect).toContainText(/Layers Review/);

  await dialog.getByRole("button", { name: "Dry run preset" }).click();
  // The dry run routes through roundtrip handoff in the mock; the dialog
  // stays interactive (no crash) and the select keeps its value.
  await expect(presetSelect).toContainText(/Layers Review/);
});

test("metadata fix: picker fills the path; preview enables apply", async ({ page }) => {
  await boot(page, "source_images");
  await openToolsDialog(page, "Fix Output Metadata");

  const dialog = page.getByRole("dialog", { name: "Fix Output Metadata" });
  await expect(dialog).toBeVisible();

  const pathInput = dialog.getByLabel("fix-metadata-path");
  const preview = dialog.getByRole("button", { name: "Preview metadata change" });
  const apply = dialog.getByRole("button", { name: "Apply previewed change" });
  await expect(preview).toBeDisabled();
  await expect(apply).toBeDisabled();

  // The browser-mock picker returns a deterministic synthetic file.
  await dialog.getByRole("button", { name: "Choose..." }).click();
  await expect(pathInput).toHaveValue(/pano-final\.png$/);

  await preview.click();
  await expect(apply).toBeEnabled();
  // The preview response renders current vs target metadata summaries.
  await expect(dialog.getByText(/Backup:/)).toBeVisible();
  await apply.click();
});
