import { expect, test } from "@playwright/test";
import { boot, mockUrl } from "./harness";

/**
 * Shell visual baseline.
 *
 * Chromium-only by project filter (see playwright.config.ts `shots`): pixel
 * baselines are only comparable within one browser engine. Animations are
 * disabled and the font stack is forced to a fixed set so the captures stay
 * stable across runs (see `use.stylePath` in the config).
 *
 * The baselines under e2e/__screenshots__/workbench/ are shared review artifacts:
 * re-run `pnpm run e2e` and commit the refreshed files when the shell chrome
 * or a panel's content changes intentionally (`--update-snapshots`), and
 * treat unexpected drift as a regression signal.
 */

test.describe("shell visual baselines", () => {
  test("full main window (Project Assistant wizard)", async ({ page }) => {
    await boot(page, "assistant");
    await expect(page.getByRole("heading", { level: 1, name: "Project Assistant" })).toBeVisible();
    // Wait for the wizard strip's mocked thumbnails.
    await page.waitForFunction(
      () =>
        document.querySelectorAll(".pt-assistant-thumb img[src]").length >=
        Math.min(12, document.querySelectorAll(".pt-assistant-thumb").length),
    );
    await expect(page).toHaveScreenshot("shell-project-assistant.png", { fullPage: false });
  });

  test("toolbar row", async ({ page }) => {
    await boot(page, "assistant");
    // The compact ~28px toolbar row is the shell's first chrome band.
    await expect(page.getByRole("button", { name: "New Project" })).toBeVisible();
    await expect(page.locator(".pt-toolbar")).toHaveScreenshot("shell-toolbar.png");
  });

  test("sidebar with the active tile + mode radio", async ({ page }) => {
    await boot(page, "source_images");
    const active = page.locator('.pt-sidebar-item-active[data-panel-id="source_images"]');
    await expect(active).toBeVisible();
    await expect(page.locator(".pt-sidebar")).toHaveScreenshot("shell-sidebar.png");
  });

  test("PtWindow frames (Panorama Editor + Detail Viewer)", async ({ page }) => {
    await boot(page, "source_images");
    await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
    // The main toolbar row (the windows carry their own PtToolbars now).
    const toolbar = page.locator(".pt-toolbar").first();
    // Toggle both windows open from the toolbar + menu.
    await page.getByRole("button", { name: "Tools", exact: true }).click();
    await page.getByRole("button", { name: "Detail Viewer", exact: true }).click();
    await expect(page.locator('[data-pt-window="panorama_editor"]')).toBeVisible();
    await expect(page.locator('[data-pt-window="detail_viewer"]')).toBeVisible();
    // Pin the renderer state before capturing: the live-canvas pixels and the
    // GPU-live badge differ between the WebGL2 path and the engine-frame
    // fallback (the old baseline froze the fallback state of a degraded
    // machine), and an unsettled first frame shows transient wires.
    await expect(page.getByTestId("pe-canvas")).toHaveAttribute("data-pe-renderer", "webgl2");
    await page.waitForFunction(() => {
      const canvas = document.querySelector(".pe-canvas") as HTMLCanvasElement | null;
      return !!canvas && canvas.width > 0 && canvas.height > 0;
    });
    await page.waitForTimeout(400);
    await expect(page.locator(".pt-main")).toHaveScreenshot("shell-ptwindows.png");
    // Toolbar PE toggle shows the active (accent pill) state.
    await expect(toolbar).toBeVisible();
  });

  // ---- Panorama Editor + Detail Viewer baselines ----

  test("Panorama Editor window", async ({ page }) => {
    await boot(page, "source_images");
    await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
    const pe = page.locator('[data-pt-window="panorama_editor"]');
    await expect(page.getByTestId("panorama-editor-window")).toBeVisible();
    // Wait for the live renderer (WebGL2 in the shots project) and its first
    // textured frames — the compat <img> fallback would be a different look.
    await expect(page.getByTestId("pe-canvas")).toHaveAttribute("data-pe-renderer", "webgl2");
    await page.waitForFunction(() => {
      const canvas = document.querySelector(".pe-canvas") as HTMLCanvasElement | null;
      return !!canvas && canvas.width > 0 && canvas.height > 0;
    });
    // Open the Display section so the baseline pins the accordion.
    await page.getByTestId("pe-section-display").click();
    await expect(page.getByText("Exposure:")).toBeVisible();
    await page.waitForTimeout(400);
    await expect(pe).toHaveScreenshot("pe-panorama-editor.png");
  });

  test("Detail Viewer window", async ({ page }) => {
    await boot(page, "source_images");
    await page.getByRole("button", { name: "Tools", exact: true }).click();
    await page.getByRole("button", { name: "Detail Viewer", exact: true }).click();
    const dv = page.locator('[data-pt-window="detail_viewer"]');
    await expect(page.getByTestId("detail-viewer-window")).toBeVisible();
    // The sample frame renders through the mocked detail_view_render seam.
    await page.waitForFunction(() => {
      const frame = document.querySelector(".dv-frame") as HTMLImageElement | null;
      return !!frame && frame.src.length > 0;
    });
    await page.waitForTimeout(250);
    await expect(dv).toHaveScreenshot("pe-detail-viewer.png");
  });

  test("PtAlert pattern", async ({ page }) => {
    await page.goto(mockUrl("source_images"));
    // The alert widget is demonstrated through the shared widget markup so
    // the baseline pins the alert pattern without faking a trigger
    // (the trigger itself is covered by the stale-solution test).
    await page.waitForFunction(() => !!document.querySelector(".pt-toolbar"));
    await page.evaluate(() => {
      const layer = document.createElement("div");
      layer.innerHTML = `
        <div class="pt-alert-backdrop">
          <div role="alertdialog" aria-label="Control points were edited" class="pt-alert">
            <div class="pt-alert-title">
              <svg aria-hidden="true" class="pt-icon pt-alert-badge" width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round">
                <path d="M8.7 3.2 2.4 14.3a1.5 1.5 0 0 0 1.3 2.2h12.6a1.5 1.5 0 0 0 1.3-2.2L11.3 3.2a1.5 1.5 0 0 0-2.6 0Z"></path>
                <path d="M10 7.5v4M10 13.9v.1"></path>
              </svg>
              <span>Control points were edited</span>
            </div>
            <div class="pt-alert-message">The optimizer will re-solve from the edited control points.</div>
            <label class="pt-checkbox-row"><input type="checkbox" checked /><span>Skip this question from now on</span></label>
            <div class="pt-alert-buttons"><button class="pt-btn">Cancel</button><button class="pt-btn pt-btn-primary">OK</button></div>
          </div>
        </div>`;
      document.body.appendChild(layer);
    });
    await expect(
      page.getByRole("alertdialog", { name: "Control points were edited" }),
    ).toBeVisible();
    await expect(page.locator(".pt-alert-backdrop")).toHaveScreenshot("shell-ptalert.png");
  });

  test("in-window menu bar with an open menu", async ({ page }) => {
    await boot(page, "source_images");
    await page.getByRole("button", { name: "Tools", exact: true }).click();
    await expect(page.getByRole("button", { name: "Batch Builder..." })).toBeVisible();
    // Page-level clip: the bar plus the open popup region below it.
    await expect(page).toHaveScreenshot("shell-menubar.png", {
      clip: { x: 0, y: 0, width: 420, height: 340 },
    });
  });

  test("Image Parameters table", async ({ page }) => {
    await boot(page, "image_parameters");
    const table = page.getByTestId("image-parameters-panel");
    await expect(table).toBeVisible();
    // Thumbnails load through the mocked preview seams before the capture.
    await page.waitForFunction(
      () =>
        document.querySelectorAll(".pt-ip-thumb img[src]").length >=
        2 * Math.min(4, document.querySelectorAll("tr[data-image-id]").length),
    );
    await expect(page.locator(".pt-main")).toHaveScreenshot("image-parameters-table.png");
  });

  test("Image Parameters table scrolled right", async ({ page }) => {
    await boot(page, "image_parameters");
    const scroll = page.locator(".pt-ip-scroll");
    await expect(scroll).toBeVisible();
    await page.waitForFunction(
      () =>
        document.querySelectorAll(".pt-ip-thumb img[src]").length >=
        2 * Math.min(4, document.querySelectorAll("tr[data-image-id]").length),
    );
    await page.evaluate(() => {
      const el = document.querySelector(".pt-ip-scroll");
      if (el) el.scrollLeft = el.scrollWidth;
    });
    await page.waitForTimeout(150);
    await expect(page.locator(".pt-main")).toHaveScreenshot("image-parameters-scrolled-right.png");
  });

  test("Image Parameters inline editor", async ({ page }) => {
    await boot(page, "image_parameters");
    const firstRow = page.locator("tr[data-image-id]").first();
    await firstRow.locator("td").nth(3).locator(".pt-ip-cell-text").dblclick();
    await expect(firstRow.getByRole("textbox", { name: /Yaw — / })).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("image-parameters-inline-editor.png");
  });

  // ---- panel baselines ----

  test("Source Images table", async ({ page }) => {
    await boot(page, "source_images");
    const panel = page.getByTestId("source-images-panel");
    await expect(panel).toBeVisible();
    // Thumbnails load through the mocked preview seam before the capture.
    await page.waitForFunction(() => {
      const rows = document.querySelectorAll(".pt-source-images-table tr[data-image-id]");
      const thumbs = document.querySelectorAll(".pt-source-images-table img[src]");
      return rows.length > 0 && thumbs.length >= Math.min(4, rows.length);
    });
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-source-images.png");
  });

  test("Lens Settings panel", async ({ page }) => {
    await boot(page, "lens_settings");
    await expect(page.getByTestId("lens-settings-panel")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-lens-settings.png");
  });

  test("Crop panel", async ({ page }) => {
    await boot(page, "crop");
    await expect(page.getByTestId("crop-panel")).toBeVisible();
    // The large view renders through the mocked editor preview seam.
    await page.waitForFunction(() => !!document.querySelector(".pt-crop-canvas img[src]"));
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-crop.png");
  });

  test("Project Settings panel", async ({ page }) => {
    await boot(page, "project_settings");
    await expect(page.getByTestId("project-settings-panel")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-project-settings.png");
  });

  test("Project Settings panel scrolled to the extras section", async ({ page }) => {
    await boot(page, "project_settings");
    await expect(page.getByTestId("project-settings-panel")).toBeVisible();
    // The panel's bottom content is
    // the rig/stereo "AuraStitch extras" disclosure — open it, then scroll.
    await page.getByText("AuraStitch extras").click();
    await expect(page.getByText("Multi-camera Rig")).toBeVisible();
    await page.evaluate(() => {
      const el = document.querySelector(".pt-panel-scroll");
      if (el) el.scrollTop = el.scrollHeight;
    });
    await page.waitForTimeout(150);
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-project-settings-scrolled.png");
  });

  test("Preview panel", async ({ page }) => {
    await boot(page, "preview");
    await expect(page.getByTestId("preview-panel")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-preview.png");
  });

  test("Metadata panel", async ({ page }) => {
    await boot(page, "metadata");
    await expect(page.getByTestId("metadata-panel")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-metadata.png");
  });

  test("Lens Database dialog open", async ({ page }) => {
    await boot(page, "lens_settings");
    await page.getByRole("button", { name: "Tools", exact: true }).click();
    await page.getByRole("button", { name: "Lens Database", exact: true }).click();
    const dialog = page.locator('[data-pt-window="lens_database"]');
    await expect(dialog).toBeVisible();
    await expect(page.getByTestId("lens-database-dialog")).toBeVisible();
    await expect(dialog).toHaveScreenshot("panel-lens-database-dialog.png");
  });

  // ---- panel baselines ----

  test("Control Points editor", async ({ page }) => {
    await boot(page, "control_points");
    const panel = page.getByTestId("control-points-panel");
    await expect(panel).toBeVisible();
    // Thumbnails load through the mocked preview seam before the capture.
    await page.waitForFunction(
      () => document.querySelectorAll(".pt-cp-thumbs img[src]").length >= 4,
    );
    // The right-hand pair list fills from the mocked cp_list response.
    await page.waitForFunction(() => document.querySelectorAll(".pt-cp-list-row").length >= 2);
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-control-points.png");
  });

  test("Optimizer panel simple", async ({ page }) => {
    await boot(page, "optimizer");
    await expect(page.getByTestId("optimizer-panel")).toBeVisible();
    await expect(page.getByText("Anchor image:")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-optimizer.png");
  });

  test("Optimizer panel advanced", async ({ page }) => {
    await boot(page, "optimizer");
    await expect(page.getByTestId("optimizer-panel")).toBeVisible();
    await page
      .getByTestId("optimizer-panel")
      .getByText(/^Advanced/)
      .click();
    await expect(page.getByTestId("opt-global-matrix")).toBeVisible();
    await expect(page.getByTestId("opt-per-image")).toBeVisible();
    // The right-hand "Use control points of:" column must be inside
    // the captured viewport (a layout regression pushes it out of view).
    await expect(page.getByTestId("opt-use-cp")).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-optimizer-advanced.png");
  });

  test("Control Points table dock", async ({ page }) => {
    await boot(page, "image_parameters");
    // Open the dock from the Tools menu (its persisted state starts closed).
    await page.getByRole("button", { name: "Tools", exact: true }).click();
    await page.getByRole("button", { name: "Control Points Table" }).click();
    const dock = page.getByTestId("cp-table-dock");
    await expect(dock).toBeVisible();
    await expect(page.getByTestId("cp-table")).toBeVisible();
    // Rows arrive from the mocked cp_list response.
    await page.waitForFunction(
      () => document.querySelectorAll('[data-testid="cp-table-rows"] tbody tr').length >= 3,
    );
    await expect(dock).toHaveScreenshot("cp-table-dock.png");
  });

  test("stale-solution PtAlert", async ({ page }) => {
    await boot(page, "source_images");
    // Make the mock's solution stale through a real CP mutation (Delete All
    // sets `solution_stale` in the browser-mock), then run Project ▸
    // Preview: the stale-solution gate raises the live PtAlert.
    const menubar = page.locator(".pt-menubar");
    await menubar.getByRole("button", { name: "Control Points" }).click();
    await page.getByRole("button", { name: "Delete All Control Points" }).click();
    await menubar.getByRole("button", { name: "Project", exact: true }).click();
    await page.getByRole("button", { name: "Preview", exact: true }).click();
    const alert = page.getByRole("alertdialog", { name: "The alignment is out of date" });
    await expect(alert).toBeVisible();
    await expect(page.locator(".pt-alert-backdrop")).toHaveScreenshot("ptalert-stale-solution.png");
  });

  // ---- Exposure / Create / Batch / Preferences / About baselines ----

  test("Exposure panel", async ({ page }) => {
    await boot(page, "exposure");
    await expect(page.getByTestId("exposure-panel")).toBeVisible();
    // The plots load through the mocked preview seam + the stored curve.
    await page.waitForFunction(
      () =>
        !!document.querySelector(
          '[data-testid="vignetting-plot"], [data-testid="Camera response curve"]',
        ),
    );
    await page.waitForTimeout(300);
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-exposure.png");
  });

  test("Create Panorama panel", async ({ page }) => {
    await boot(page, "create_panorama");
    await expect(page.getByTestId("create-panorama-panel")).toBeVisible();
    await expect(page.getByRole("combobox", { name: "File format:" })).toBeVisible();
    await expect(page.locator(".pt-main")).toHaveScreenshot("panel-create-panorama.png");
  });

  test("Batch Stitcher surface with a queued job", async ({ page }) => {
    await boot(page, "create_panorama");
    await expect(page.getByTestId("create-panorama-panel")).toBeVisible();
    // Queue through the real send flow (the mock implements the batch
    // commands), then capture the surface with the job row + log strip.
    await page.getByRole("button", { name: "Save and send to Batch Stitcher" }).click();
    const surface = page.getByTestId("batch-stitcher-surface");
    await expect(surface).toBeVisible();
    await expect(page.getByTestId("batch-queue-table").locator("tbody tr").first()).toBeVisible();
    await page.locator('[data-testid="batch-queue-table"] tbody tr').first().click();
    await page.waitForTimeout(300);
    await expect(surface).toHaveScreenshot("batch-stitcher-surface.png");
  });

  test("Camera Database dialog", async ({ page }) => {
    await boot(page, "lens_settings");
    await page.getByRole("button", { name: /Camera database/ }).click();
    const dialog = page.getByTestId("camera-database-dialog");
    await expect(dialog).toBeVisible();
    await expect(page.getByText("samsung / SM-S911B")).toBeVisible();
    await expect(dialog).toHaveScreenshot("panel-camera-database-dialog.png");
  });

  test("Preferences dialog tabs", async ({ page }) => {
    await boot(page, "lens_settings");
    await page.locator(".pt-menubar").getByRole("button", { name: "Tools", exact: true }).click();
    await page.getByRole("button", { name: /^Preferences/ }).click();
    const dialog = page.getByTestId("preferences-dialog");
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveScreenshot("prefs-general.png");
    for (const [tabId, file] of [
      ["default_settings", "prefs-default-settings.png"],
      ["folders_files", "prefs-folders-files.png"],
      ["viewers", "prefs-viewers.png"],
      ["cp_editor", "prefs-cp-editor.png"],
      ["cp_generator", "prefs-cp-generator.png"],
      ["advanced", "prefs-advanced.png"],
    ] as const) {
      await page.locator(`[data-testid="prefs-tab-${tabId}"]`).click();
      await page.waitForTimeout(200);
      await expect(dialog).toHaveScreenshot(file);
    }
  });

  test("About dialog", async ({ page }) => {
    await boot(page, "lens_settings");
    await page.locator(".pt-menubar").getByRole("button", { name: "Help" }).click();
    await page.getByRole("button", { name: "About AuraStitch" }).click();
    const dialog = page.getByTestId("about-dialog");
    await expect(dialog).toBeVisible();
    await expect(dialog).toHaveScreenshot("about-dialog.png");
  });
});
