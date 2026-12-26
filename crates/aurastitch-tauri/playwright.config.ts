import { defineConfig, devices } from "@playwright/test";
import path from "node:path";

// Golden-flow e2e against the browser-mock profile, and the
// shell visual baselines. The specs drive the real browser shell over
// the full mocked IPC surface — no Tauri backend. Role/text assertions only,
// except the dedicated `shots` project (chromium-only) that maintains the
// committed pixel baselines in e2e/__screenshots__/workbench/.
const STABLE_VISUAL_CSS = path.resolve("e2e/stable-visual.css");

export default defineConfig({
  testDir: "e2e",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 1 : 0,
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  snapshotPathTemplate: "{testDir}/__screenshots__/workbench/{arg}{ext}",
  use: {
    baseURL: "http://127.0.0.1:1420",
    trace: "retain-on-failure",
    // Stable-font + animation-disabled settings for the visual baselines
    // (applied as an injected stylesheet to every page).
    stylePath: STABLE_VISUAL_CSS,
  },
  expect: {
    toHaveScreenshot: {
      animations: "disabled",
      caret: "hide",
      // Generous global tolerance: the baselines track shell-chrome drift,
      // not sub-pixel rendering noise across machines.
      maxDiffPixelRatio: 0.02,
    },
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
      testIgnore: /shell-screenshots|pe-gl-render|pe-gl-parity/,
    },
    {
      name: "webkit",
      use: { ...devices["Desktop Safari"] },
      testIgnore: /shell-screenshots|pe-gl-render|pe-gl-parity/,
    },
    {
      // Pixel baselines are only comparable within one browser engine, so the
      // shell screenshots run in a dedicated chromium-only project. The
      // GL-parity fixtures (pe-gl-parity) live here too: they need real WebGL2
      // (SwiftShader under xvfb in CI, software-GL matrix).
      //
      // pe-gl-parity is excluded from the default sweep on purpose: this
      // config's webServer is the Vite DEV server, whose lazy dependency
      // optimization fires mid-suite page reloads that destroy in-flight
      // capture evaluates (the "Execution context was destroyed" race). The
      // parity gate therefore runs against the static preview build via
      // `npm run test:gl-parity` (scripts/test-gl-parity.mjs sets GL_PARITY=1
      // and serves `vite preview`); only that entrypoint is deterministic.
      name: "shots",
      testMatch: /shell-screenshots|pe-gl-render|pe-gl-parity/,
      testIgnore: process.env.GL_PARITY ? undefined : /pe-gl-parity/,
      use: { ...devices["Desktop Chrome"] },
    },
  ],
  webServer: {
    command: "npm run dev",
    url: "http://127.0.0.1:1420",
    // The GL-parity gate runner (scripts/test-gl-parity.mjs) starts its own
    // static preview on this port and then spawns Playwright with the
    // ambient environment — which on CI sets CI=true. Reuse must stay
    // enabled there or the child aborts on the occupied port before any
    // test runs (the runner verifies the server is its own).
    reuseExistingServer: !process.env.CI || process.env.GL_PARITY === "1",
    timeout: 120_000,
  },
});
