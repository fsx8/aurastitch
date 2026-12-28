import path from "node:path";
import { defineConfig, devices } from "@playwright/test";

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
  // CI renders WebGL in software on a few cores.
  timeout: process.env.CI ? 180_000 : 30_000,
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  snapshotPathTemplate: "{testDir}/__screenshots__/workbench/{arg}{ext}",
  use: {
    baseURL: "http://127.0.0.1:1420",
    trace: "retain-on-failure",
    // The app follows the system by default; the tests must not.
    colorScheme: "dark",
  },
  expect: {
    timeout: process.env.CI ? 30_000 : 5_000,
    toHaveScreenshot: {
      animations: "disabled",
      caret: "hide",
      // Stable fonts and no transitions while a baseline is taken.
      stylePath: STABLE_VISUAL_CSS,
      // Generous global tolerance: the baselines track shell-chrome drift,
      // not sub-pixel rendering noise across machines.
      maxDiffPixelRatio: 0.02,
    },
  },
  projects: [
    {
      name: "chromium",
      use: { ...devices["Desktop Chrome"] },
      testIgnore: /shell-screenshots|picture-|pe-gl-render|pe-gl-parity/,
    },
    {
      // The Picture window draws all the time, which takes every core where
      // WebGL runs in software. CI gives these their own machines.
      name: "picture",
      use: { ...devices["Desktop Chrome"] },
      testMatch: /picture-/,
      testIgnore: /picture-screenshots/,
    },
    {
      name: "webkit",
      // The preset claims macOS, and the app picks Cmd or Ctrl from that. Off
      // macOS, say what WebKitGTK says.
      use:
        process.platform === "darwin"
          ? { ...devices["Desktop Safari"] }
          : {
              ...devices["Desktop Safari"],
              userAgent:
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
            },
      testIgnore: /shell-screenshots|picture-screenshots|pe-gl-render|pe-gl-parity/,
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
      // `pnpm run test:gl-parity` (scripts/test-gl-parity.mjs sets GL_PARITY=1
      // and serves `vite preview`); only that entrypoint is deterministic.
      name: "shots",
      testMatch: /shell-screenshots|picture-screenshots|pe-gl-render|pe-gl-parity/,
      testIgnore: process.env.GL_PARITY ? undefined : /pe-gl-parity/,
      use: {
        ...devices["Desktop Chrome"],
        // Same glyph widths and grey smoothing on every platform.
        launchOptions: {
          args: [
            "--font-render-hinting=none",
            "--disable-lcd-text",
            // The parity limits are for software GL, which a machine with a
            // graphics chip only uses when told to.
            ...(process.env.GL_PARITY
              ? ["--use-angle=swiftshader", "--enable-unsafe-swiftshader"]
              : []),
          ],
        },
      },
    },
  ],
  webServer: {
    command: "pnpm dev",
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
