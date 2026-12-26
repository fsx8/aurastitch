import { expect, test } from "@playwright/test";
import { boot } from "./harness";

// The create/export flow was never driven in e2e (only the format
// dropdown's visibility was screenshot-baseline'd). This drives the primary
// button through the mock job system: queued job -> progress dialog ->
// background -> the job lands in Job History.

test("create panorama queues a job, shows progress, and lands in Job History", async ({
  page,
}) => {
  await boot(page, "project_assistant");

  await page.getByRole("button", { name: "Create panorama…", exact: true }).click();
  const createButton = page.getByRole("button", { name: "Create Panorama", exact: true });
  await expect(createButton).toBeEnabled({ timeout: 15_000 });
  await createButton.click();

  // The modal progress dialog hosts the running job.
  const progressDialog = page.getByTestId("job-progress-dialog");
  await expect(progressDialog).toBeVisible({ timeout: 15_000 });

  // Run in Background dismisses the modal without cancelling the job.
  const background = page.getByRole("button", { name: /Run in Background/ });
  if (await background.isVisible()) {
    await background.click();
  }
  await expect(progressDialog).toBeHidden();

  // The job is in the queue (Job History lists the synthetic create job).
  await page.getByRole("button", { name: "Tools", exact: true }).click();
  // Submenu opens on hover; the row's click handler toggles it closed.
  await page.getByRole("button", { name: "AuraStitch", exact: true }).hover();
  await page.getByRole("button", { name: "Job History", exact: true }).click();
  const history = page.getByRole("dialog", { name: "Job History" });
  await expect(history).toBeVisible();
  await expect(history.getByText(/create_panorama|Create Panorama/i).first()).toBeVisible();
});
