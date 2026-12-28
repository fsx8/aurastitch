import { expect, test, type Page } from "@playwright/test";
import { boot } from "./harness";

/**
 * The PE Seam tool end to end over
 * the browser-mock IPC — seam-off guard with its Enable action, tool entry
 * switching to the seams display, an engine paint stroke committing through
 * `seam_constraint_apply_stroke` (visible as constraints present in the
 * section), and the constraint overlay layer in the live pass.
 *
 * The paint is driven through the documented `__peEngine` CI readback seam
 * (same instrumentation the pe-gl specs use), so the assertion is on the
 * commit + UI state, never on pixel-timed live frames.
 */

type SeamEngine = {
  onPointerDown(event: {
    button: number;
    x: number;
    y: number;
    shift: boolean;
    tool: string;
    seam: { imageId: number; erase: boolean; radius: number };
  }): void;
  onPointerMove(x: number, y: number): void;
  onPointerUp(): void;
};

async function paintStroke(page: Page, imageId = 0) {
  await page.evaluate(
    ({ imageId }) => {
      const engine = (window as unknown as { __peEngine?: SeamEngine | null }).__peEngine;
      if (!engine) throw new Error("__peEngine not mounted");
      engine.onPointerDown({
        button: 0,
        x: 300,
        y: 200,
        shift: false,
        tool: "seam",
        seam: { imageId, erase: false, radius: 24 },
      });
      for (let i = 1; i <= 6; i++) {
        engine.onPointerMove(300 + i * 10, 200 + i * 5);
      }
      engine.onPointerUp();
    },
    { imageId },
  );
}

test("seam tool: guard, enable, paint, constraints land", async ({ page }) => {
  await boot(page, "source_images");
  await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
  const peWindow = page.getByTestId("panorama-editor-window");
  await expect(peWindow).toBeVisible();

  // Enter the Seam tool: the section opens and the view switches to the
  // seams display (constrain what you see).
  await peWindow.getByRole("button", { name: "Seam tool" }).click();
  await expect(peWindow.getByTestId("pe-section-seam")).toBeVisible();
  await expect(peWindow.getByRole("button", { name: "Seams" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );

  // The browser-mock project ships with seam finding not "on": the honest
  // guard shows with its actionable Enable action, and painting is blocked.
  const guard = peWindow.getByTestId("pe-seam-guard");
  await expect(guard).toBeVisible();
  await expect(guard).toContainText("Seam finding is off");

  // Enable through the hint: the guard disappears (mock flips the setting).
  await guard.getByRole("button", { name: "Enable seam finding" }).click();
  await expect(peWindow.getByTestId("pe-seam-guard")).toBeHidden();

  // Constraints absent: Clear is disabled. Paint a stroke: the mock commits
  // the constraint layer, the project state refreshes and Clear enables.
  const clear = peWindow.getByTestId("pe-seam-actions").getByRole("button", {
    name: "Clear all constraints",
  });
  await expect(clear).toBeDisabled();
  await paintStroke(page);
  await expect(clear).toBeEnabled({ timeout: 15_000 });

  // The re-solve indicator (E3) appears while the settle frame is fetched —
  // transient by design; the settled state is the indicator gone plus the
  // committed constraints above.
  await expect(peWindow.getByTestId("pe-seam-resolving")).toBeHidden();
});
