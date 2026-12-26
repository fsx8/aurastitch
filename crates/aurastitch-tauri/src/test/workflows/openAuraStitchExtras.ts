import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expect } from "vite-plus/test";

/**
 * Expand the "AuraStitch extras" disclosure of the currently open panel and
 * wait for it to actually stay open.
 *
 * The open state is panel-local, and the panel can remount once the initial
 * project state resolves — which resets a just-clicked disclosure (UX-review
 * follow-up: the sections became real buttons; unlike the old <details>,
 * closed content is now unmounted). Retrying the click inside waitFor covers
 * that reset instead of encoding test-ordering luck.
 */
export async function openAuraStitchExtras(): Promise<void> {
  await screen.findByText("AuraStitch extras");
  await waitFor(
    () => {
      const toggle = document.querySelector<HTMLElement>(".pt-disclosure-toggle");
      if (toggle && document.querySelector("[data-open='true']") === null) {
        fireEvent.click(toggle);
      }
      expect(document.querySelector("[data-open='true']")).not.toBeNull();
    },
    { timeout: 2000 },
  );
}
