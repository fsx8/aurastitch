import { execSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
/**
 * GL-parity gate runner (`pnpm run test:gl-parity`).
 *
 * Serves a static development-mode build (`vite build --mode development`
 * bakes DEV=true so the browser-mock runtime installs) via `vite preview`,
 * then runs the parity spec against it (playwright reuses the running server
 * via reuseExistingServer).
 *
 * The build pins NODE_ENV=development explicitly: in Vite 5, `import.meta.env.DEV`
 * follows NODE_ENV and `vite build` defaults it to "production" when unset, so an
 * ambient-NODE_ENV-free shell (any fresh machine/CI) would tree-shake the
 * browser-mock runtime out of the bundle and the warm pass would fail on the
 * "expects the Tauri runtime" page.
 *
 * Rationale: the Vite DEV server's lazy dependency optimization fires
 * mid-suite page reloads that destroy capture contexts, and boot time under
 * a cold optimizer is unbounded — a static preview build has neither
 * problem, so the gate is deterministic. One worker at a time keeps
 * SwiftShader renders reliable; the generous timeout covers cold boots.
 *
 * This runner is the parity gate's ONLY entrypoint: GL_PARITY=1 un-ignores
 * pe-gl-parity in the shots project (playwright.config.ts), whose default
 * sweep excludes it because the dev-server reload class above also fires
 * when the spec rides along with the full `pnpm run e2e` suite.
 */
import { chromium } from "@playwright/test";

const URL_BASE = "http://127.0.0.1:1420";
const FIXTURE_DIR_FOR_WARMUP = "e2e/__fixtures__/gl-parity";

const cleanup = (server, code) => {
  server?.kill("SIGTERM");
  setTimeout(() => {
    try {
      server?.kill("SIGKILL");
    } catch {
      /* already gone */
    }
    process.exit(code);
  }, 1500);
};

console.log("building development-mode bundle (vite build --mode development)…");
execSync("pnpm exec vp build --mode development", {
  stdio: "inherit",
  env: { ...process.env, NODE_ENV: "development" },
});

const server = spawn("npx", ["vite", "preview", "--port", "1420", "--strictPort"], {
  stdio: ["ignore", "pipe", "pipe"],
});
let serverLog = "";
server.stdout.on("data", (d) => (serverLog += d));
server.stderr.on("data", (d) => (serverLog += d));

// Wait for OUR vite preview (it prints the "Local:" banner). A foreign
// server holding the port makes `vite preview --strictPort` exit — running
// against it would reintroduce the dev-server reload race this runner
// exists to avoid, so any startup failure is fatal (synchronous bail; the
// cleanup() exit is deferred, so control must not fall through to the warm
// pass with a dead or foreign server).
// Vite colors its banner even when piped: strip ANSI before matching.
// eslint-disable-next-line no-control-regex
const serverLogPlain = () => serverLog.replace(/\u001B\[[0-9;]*m/g, "");
let up = false;
for (let i = 0; i < 60 && !up; i++) {
  if (server.exitCode !== null) {
    console.error(
      `preview server failed to start on :1420 (port already in use?)\n` + serverLog.slice(-2000),
    );
    cleanup(server, 1);
    process.exitCode = 1;
    throw new Error("preview server exited during startup");
  }
  up = serverLogPlain().includes("Local:");
  if (!up) await sleep(500);
}
if (!up) {
  console.error("preview server did not come up on :1420\n" + serverLog.slice(-2000));
  cleanup(server, 1);
  process.exitCode = 1;
  throw new Error("preview server did not come up on :1420");
}

// Warm pass: one full app + PE-window load (the bundle is static, so this is
// fast — it proves the mock boot before the suite starts).
let warmed = false;
try {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  // The fixture-mode boot requires the same injection the spec performs.
  const manifest = JSON.parse(fs.readFileSync("e2e/__fixtures__/gl-parity/manifest.json", "utf8"));
  const firstCase = manifest.cases[0];
  const fixture = {
    caseName: firstCase.case,
    project: JSON.parse(
      fs.readFileSync(path.join("e2e/__fixtures__/gl-parity", firstCase.project), "utf8"),
    ),
    images: [0, 1, 2].map((id) => ({
      id,
      pngBase64: fs
        .readFileSync(path.join(FIXTURE_DIR_FOR_WARMUP, `images/gl-parity-${id}.png`))
        .toString("base64"),
    })),
    gains: firstCase.gains,
  };
  await page.addInitScript((injected) => {
    window.__GL_PARITY_FIXTURE__ = injected;
  }, fixture);
  await page.goto(`${URL_BASE}/?mode=browser-mock&tab=source_images&fixture=gl-parity`);
  await page.getByRole("heading", { level: 1 }).waitFor({ timeout: 120_000 });
  await page
    .getByRole("button", { name: "Panorama Editor", exact: true })
    .click({ timeout: 120_000 });
  await page.getByTestId("panorama-editor-window").waitFor({ timeout: 120_000 });
  await page.getByTestId("pe-canvas").waitFor({ timeout: 120_000 });
  warmed = true;
  await browser.close();
  console.log("preview warmed (mock boot + PE canvas verified)");
} catch (err) {
  console.error("warm pass failed:", String(err).slice(0, 400));
}

if (!warmed) {
  console.error("refusing to run the parity suite against an unverified server");
  cleanup(server, 1);
  throw new Error("warm pass failed");
}

const run = spawn(
  "npx",
  [
    "playwright",
    "test",
    "pe-gl-parity.spec.ts",
    "--project=shots",
    "--workers=1",
    "--timeout=180000",
  ],
  { stdio: "inherit", env: { ...process.env, GL_PARITY: "1" } },
);
run.on("close", (code) => cleanup(server, code ?? 1));
run.on("error", () => cleanup(server, 1));
