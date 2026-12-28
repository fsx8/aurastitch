import fs from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { channelDelta, ssimGrayscale, type RgbaImage } from "./gl-parity/ssim";

/**
 * GL-parity fixtures: the live WebGL2 renderer's
 * warped and blended frames vs the engine `editor_render_preview` path
 * (`Pipeline::stitch_preview`), 512px per projection × lens type, gains
 * mirrored through the production RenderExtras seam.
 *
 * Fixtures come from `crates/aurastitch-tests/src/bin/pe_frame_fixtures.rs`
 * (regenerate: `cargo run -p aurastitch-tests --bin pe_frame_fixtures`).
 *
 * Comparison semantics (this header + e2e/gl-parity/ssim.ts are the contract):
 * - blended: the PE's blended mode vs the 3-image engine preview (the
 *   production preview parity, feather overlaps included);
 * - warped: the PE's warped mode with layers 1..2 hidden (production Scene
 *   visibility path) vs the engine's single-image ("solo0") preview — the
 *   engine has no unblended last-on-top mosaic, and for a sole contributor
 *   the feather blend normalizes back to the exact warp.
 * The settle path (cross-dissolve) is never triggered: no pointer events.
 * Captures read the GL drawing buffer synchronously via `Renderer.draw()` +
 * `canvas.toDataURL()` in one task, so overlays (SVG layer) and the
 * checkerboard never enter the compared pixels.
 *
 * Chromium-only (shots project): needs real WebGL2 (SwiftShader in CI).
 */

type FixtureCase = {
  case: string;
  projection: string;
  lens: string;
  project: string;
  engine: string;
  engineWarpedRef: string;
  width: number;
  height: number;
  gains: Record<string, [number, number, number]>;
  /** Source images of this case, when it does not use the shared three. */
  images?: string[];
};

const FIXTURE_DIR = path.resolve("e2e/__fixtures__/gl-parity");
const EVIDENCE_DIR = path.resolve("test-results/gl-parity");
/** Side-by-side evidence for these cases (plus every failure). */
const SAMPLE_CASES = new Set(["rectilinear-pinhole", "spherical-strongk1", "cylindrical-pinhole"]);

// Warped keeps the design-doc §9 bar. Blended carries a documented
// deviation: the engine's quick preview blends GAMMA-space u8 samples
// (warp.rs sample_bilinear_rgba8 → put_pixel), while the renderer blends
// scene-linear per the design (§8) — full-amplitude disagreement at sharp
// dark edges (the fixture's marker lines), concentrated in <2% of pixels,
// which is why the blended SSIM bar sits at 0.99 and the delta gate uses
// the p99.9 (max stays reported, not gated).
const WARPED_SSIM_THRESHOLD = 0.995;
const BLENDED_SSIM_THRESHOLD = 0.99;
const DELTA_P999_THRESHOLD = 48;

// Per-case ratchet exceptions (2026-10-10, post camera-y-negation fix). The
// former blanket tier-2 family (19 cases at 0.9825/0.98/192) is retired: the
// wrap01 seam fix (GLSL fract(1.0) rendered the opposite edge direction on
// the last canvas column — 178 of vedutismo-pinhole's 359 diff pixels) and
// double-single ray-gen chains (vedutismo's -s*d + sqrt(disc) cancellation,
// stereographic's hemisphere crossing, strong-radtan's radial polynomial)
// lifted 35/39 cases over the base bars outright. The ADR-0011 camera-y
// negation then turned out to have reached lens.ts + the wgsl but missed
// this shader — the honest (cache-purged) post-ADR-0011 fixtures met a
// renderer that sampled every source vertically mirrored and went 41/41 red
// until the negation landed here. The four residuals below carry the
// re-measured values (2026-10-10) with headroom — a ratchet, any regression
// beyond them fails; everything else is held to the design-§9 base bars.
// Remaining deltas concentrate at strongk1 sharp marker lines sampled
// sub-pixel and are amplified in blended mode by the documented engine
// gamma-blend deviation.
const PARITY_EXCEPTIONS: Record<
  string,
  { warpedSsim?: number; blendedSsim?: number; deltaP999?: number }
> = {
  "cylindrical-strongk1": { deltaP999: 52 },
  "stereographic-strongk1": { blendedSsim: 0.9865 },
  "stereographic_down-strongk1": { blendedSsim: 0.989 },
  "vedutismo-strongk1": { warpedSsim: 0.9935 },
};

const manifest = JSON.parse(fs.readFileSync(path.join(FIXTURE_DIR, "manifest.json"), "utf8")) as {
  version: number;
  cases: FixtureCase[];
};

// The mock boot can fire one app-initiated reload while a capture evaluate is
// in flight (execution-context destroyed); pixel comparisons are
// deterministic, so a bounded retry only absorbs that race.
test.describe.configure({ retries: 2 });

// Boot (cold Vite optimizer + SwiftShader texture uploads) eats into the
// default 30s test timeout; the parity math itself takes seconds. Give the
// whole per-case flow room — the timeout otherwise lands mid-evaluate and
// reads like a renderer hang.
test.setTimeout(180_000);

/** True source-image size straight from the PNG IHDR (never scaled). */
const SOURCE_SIZE = (() => {
  const header = fs.readFileSync(path.join(FIXTURE_DIR, "images/gl-parity-0.png"));
  return { width: header.readUInt32BE(16), height: header.readUInt32BE(20) };
})();

const sourceImages = (files: string[]) =>
  files.map((file, id) => ({
    id,
    pngBase64: fs.readFileSync(path.join(FIXTURE_DIR, file)).toString("base64"),
    width: SOURCE_SIZE.width,
    height: SOURCE_SIZE.height,
  }));
const SHARED_IMAGES = [0, 1, 2].map((id) => `images/gl-parity-${id}.png`);

for (const fixtureCase of manifest.cases) {
  test(`gl parity: ${fixtureCase.case}`, async ({ page }) => {
    const projectJson = JSON.parse(
      fs.readFileSync(path.join(FIXTURE_DIR, fixtureCase.project), "utf8"),
    );
    await page.addInitScript(
      (injected) => {
        (window as unknown as { __GL_PARITY_FIXTURE__?: unknown }).__GL_PARITY_FIXTURE__ = injected;
      },
      {
        caseName: fixtureCase.case,
        project: projectJson,
        images: sourceImages(fixtureCase.images ?? SHARED_IMAGES),
        gains: fixtureCase.gains,
      },
    );
    await page.goto("/?mode=browser-mock&tab=source_images&fixture=gl-parity");
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible({ timeout: 15_000 });
    await page.getByRole("button", { name: "Panorama Editor", exact: true }).click();
    await expect(page.getByTestId("panorama-editor-window")).toBeVisible();
    // The live renderer (not the compat engine-frame fallback).
    await expect(page.getByTestId("pe-canvas")).toHaveAttribute("data-pe-renderer", "webgl2");
    // Fixture project loaded with all three images and their textures resident.
    await page.waitForFunction(
      () => {
        const engine = (
          window as unknown as {
            __peEngine?: {
              scene: { images: unknown[] };
              textureCache: { has(id: number): boolean } | null;
            };
          }
        ).__peEngine;
        return (
          !!engine &&
          engine.scene.images.length === 3 &&
          engine.textureCache !== null &&
          [0, 1, 2].every((id) => engine.textureCache!.has(id))
        );
      },
      undefined,
      { timeout: 15_000 },
    );

    const engineB64 = fs
      .readFileSync(path.join(FIXTURE_DIR, fixtureCase.engine))
      .toString("base64");
    const engineSoloB64 = fs
      .readFileSync(path.join(FIXTURE_DIR, fixtureCase.engineWarpedRef))
      .toString("base64");

    // Identity view + deterministic captures: resize the drawing buffer to the
    // editor output, force synchronous frames, read the buffer in the same
    // task. Warped captures with layers 1..2 hidden (production visibility
    // path); blended restores all layers. The mock boot can fire one
    // app-initiated reload while this runs ("execution context was
    // destroyed"); re-wait readiness and retry the capture in that case.
    const awaitCaptureReady = async () => {
      await expect(page.getByTestId("panorama-editor-window")).toBeVisible();
      await expect(page.getByTestId("pe-canvas")).toHaveAttribute("data-pe-renderer", "webgl2");
      await page.waitForFunction(
        () => {
          const engine = (
            window as unknown as {
              __peEngine?: {
                scene: { images: unknown[] };
                textureCache: { has(id: number): boolean } | null;
              };
            }
          ).__peEngine;
          return (
            !!engine &&
            engine.scene.images.length === 3 &&
            engine.textureCache !== null &&
            [0, 1, 2].every((id) => engine.textureCache!.has(id))
          );
        },
        undefined,
        { timeout: 15_000 },
      );
    };
    let captures: { warped: string; blended: string };
    for (let attempt = 0; ; attempt++) {
      try {
        captures = await page.evaluate(() => {
          const engine = (
            window as unknown as {
              __peEngine?: {
                scene: {
                  images: Array<{ id: number; visible: boolean }>;
                  view: { baseW: number; baseH: number };
                };
                viewModel: { reset(): void; isIdentity: boolean };
                setDisplayMode(mode: "warped" | "blended"): void;
                setExposureScale(scale: number): void;
                canvasElement: HTMLCanvasElement | null;
                renderer: { draw(): void } | null;
              };
            }
          ).__peEngine;
          if (!engine || !engine.renderer || !engine.canvasElement) {
            throw new Error("pe engine/renderer not ready");
          }
          engine.viewModel.reset();
          if (!engine.viewModel.isIdentity) throw new Error("view is not identity after reset");
          engine.setExposureScale(1);
          const canvas = engine.canvasElement;
          // Renderer.draw() synchronizes the backing buffer to CSS size × DPR.
          // Pin both sizes: changing only width/height is overwritten by the
          // next draw and compares an arbitrary UI-sized frame with the fixture.
          const dpr = window.devicePixelRatio || 1;
          const cssW = `${engine.scene.view.baseW / dpr}px`;
          const cssH = `${engine.scene.view.baseH / dpr}px`;
          for (const [property, value] of Object.entries({
            position: "fixed",
            width: cssW,
            height: cssH,
            "min-width": cssW,
            "max-width": cssW,
            "min-height": cssH,
            "max-height": cssH,
            "box-sizing": "content-box",
            border: "0",
            padding: "0",
          }))
            canvas.style.setProperty(property, value, "important");
          // Lay the canvas out before its buffer is resized: Chrome 160 otherwise
          // goes on reporting the old size.
          canvas.getBoundingClientRect();
          if (canvas.width !== engine.scene.view.baseW) canvas.width = engine.scene.view.baseW;
          if (canvas.height !== engine.scene.view.baseH) canvas.height = engine.scene.view.baseH;
          const capture = (): string => {
            engine.renderer!.draw();
            if (
              canvas.width !== engine.scene.view.baseW ||
              canvas.height !== engine.scene.view.baseH
            ) {
              throw new Error(
                `fixture capture size ${canvas.width}x${canvas.height} does not match output`,
              );
            }
            return canvas.toDataURL("image/png");
          };
          for (const image of engine.scene.images) image.visible = image.id === 0;
          engine.setDisplayMode("warped");
          const warped = capture();
          for (const image of engine.scene.images) image.visible = true;
          engine.setDisplayMode("blended");
          const blended = capture();
          return { warped, blended };
        });
        break;
      } catch (err) {
        const message = String(err);
        const destroyed = message.includes("Execution context was destroyed");
        if (!destroyed || attempt >= 2) throw err;
        await awaitCaptureReady();
      }
    }

    // Decode captures + engine references in-page (2D canvas) and hand the
    // RGBA bytes to Node for the metrics (base64 keeps the evaluate payload
    // compact and serialization-safe).
    const decoded = await page.evaluate(
      async ({ warpedUrl, blendedUrl, engineUrl, engineSoloUrl }) => {
        const decode = async (src: string): Promise<ImageData> => {
          const img = new Image();
          await new Promise((resolve, reject) => {
            img.onload = resolve;
            img.onerror = reject;
            img.src = src;
          });
          const canvas = document.createElement("canvas");
          canvas.width = img.naturalWidth;
          canvas.height = img.naturalHeight;
          const ctx = canvas.getContext("2d", { willReadFrequently: true });
          if (!ctx) throw new Error("no 2d context");
          ctx.drawImage(img, 0, 0);
          return ctx.getImageData(0, 0, canvas.width, canvas.height);
        };
        const [warped, blended, engine, engineSolo] = await Promise.all([
          decode(warpedUrl),
          decode(blendedUrl),
          decode(engineUrl),
          decode(engineSoloUrl),
        ]);
        const b64 = (d: ImageData) => {
          let binary = "";
          const bytes = d.data;
          const chunk = 0x8000;
          for (let i = 0; i < bytes.length; i += chunk) {
            binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
          }
          return { width: d.width, height: d.height, rgbaBase64: btoa(binary) };
        };
        return {
          warped: b64(warped),
          blended: b64(blended),
          engine: b64(engine),
          engineSolo: b64(engineSolo),
        };
      },
      {
        warpedUrl: captures.warped,
        blendedUrl: captures.blended,
        engineUrl: `data:image/png;base64,${engineB64}`,
        engineSoloUrl: `data:image/png;base64,${engineSoloB64}`,
      },
    );

    const toRgba = (raw: { width: number; height: number; rgbaBase64: string }): RgbaImage => ({
      width: raw.width,
      height: raw.height,
      data: Uint8Array.from(Buffer.from(raw.rgbaBase64, "base64")),
    });

    const gpuBlended = toRgba(decoded.blended);
    const gpuWarped = toRgba(decoded.warped);
    const engineBlended = toRgba(decoded.engine);
    const engineWarpedRef = toRgba(decoded.engineSolo);

    const blendedSsim = ssimGrayscale(gpuBlended, engineBlended);
    const blendedDelta = channelDelta(gpuBlended, engineBlended);
    const warpedSsim = ssimGrayscale(gpuWarped, engineWarpedRef);
    const warpedDelta = channelDelta(gpuWarped, engineWarpedRef);

    const exception = PARITY_EXCEPTIONS[fixtureCase.case];
    const warpedSsimFloor = exception?.warpedSsim ?? WARPED_SSIM_THRESHOLD;
    const blendedSsimFloor = exception?.blendedSsim ?? BLENDED_SSIM_THRESHOLD;
    const p999Ceiling = exception?.deltaP999 ?? DELTA_P999_THRESHOLD;

    const summary = [
      `case=${fixtureCase.case}`,
      `blended ssim=${blendedSsim.toFixed(5)} p999=${blendedDelta.p999.toFixed(0)} maxΔ=${blendedDelta.max} hot=${blendedDelta.hotPixels}`,
      `warped   ssim=${warpedSsim.toFixed(5)} p999=${warpedDelta.p999.toFixed(0)} maxΔ=${warpedDelta.max} hot=${warpedDelta.hotPixels}`,
    ].join(" | ");

    // Per-case evidence row (assembled into the review-pack table afterwards).
    fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
    fs.writeFileSync(
      path.join(EVIDENCE_DIR, `row-${fixtureCase.case}.json`),
      JSON.stringify(
        {
          case: fixtureCase.case,
          projection: fixtureCase.projection,
          lens: fixtureCase.lens,
          blended: { ssim: blendedSsim, ...blendedDelta },
          warped: { ssim: warpedSsim, ...warpedDelta },
          exception: exception ? Object.keys(exception) : [],
          thresholds: {
            warpedSsim: warpedSsimFloor,
            blendedSsim: blendedSsimFloor,
            deltaP999: p999Ceiling,
          },
          pass:
            blendedSsim >= blendedSsimFloor &&
            warpedSsim >= warpedSsimFloor &&
            blendedDelta.p999 <= p999Ceiling &&
            warpedDelta.p999 <= p999Ceiling,
        },
        null,
        2,
      ),
    );

    const referenceUrls = {
      engineBlendedUrl: `data:image/png;base64,${engineB64}`,
      gpuBlendedUrl: captures.blended,
      engineWarpedUrl: `data:image/png;base64,${engineSoloB64}`,
      gpuWarpedUrl: captures.warped,
    };
    if (SAMPLE_CASES.has(fixtureCase.case)) {
      await writeSideBySide(page, fixtureCase.case, {
        ...referenceUrls,
        blendedSsim,
        warpedSsim,
      });
    }
    // Raw-frame dump for offline analysis (shift/edge diagnosis).
    if (process.env.GL_PARITY_DUMP) {
      const dumpDir = path.join(EVIDENCE_DIR, "raw");
      fs.mkdirSync(dumpDir, { recursive: true });
      fs.writeFileSync(
        path.join(dumpDir, `gpu-warped-${fixtureCase.case}.png`),
        Buffer.from(captures.warped.replace(/^data:image\/png;base64,/, ""), "base64"),
      );
      fs.writeFileSync(
        path.join(dumpDir, `engine-warped-${fixtureCase.case}.png`),
        Buffer.from(engineSoloB64.replace(/^data:image\/png;base64,/, ""), "base64"),
      );
      if (referenceUrls.engineBlendedUrl) {
        fs.writeFileSync(
          path.join(dumpDir, `gpu-blended-${fixtureCase.case}.png`),
          Buffer.from(captures.blended.replace(/^data:image\/png;base64,/, ""), "base64"),
        );
        fs.writeFileSync(
          path.join(dumpDir, `engine-blended-${fixtureCase.case}.png`),
          Buffer.from(
            referenceUrls.engineBlendedUrl.replace(/^data:image\/png;base64,/, ""),
            "base64",
          ),
        );
      }
    }
    const failed =
      blendedSsim < blendedSsimFloor ||
      warpedSsim < warpedSsimFloor ||
      blendedDelta.p999 > p999Ceiling ||
      warpedDelta.p999 > p999Ceiling;
    if (failed) {
      await writeDiffMaps(page, fixtureCase.case, referenceUrls);
    }

    expect(
      blendedSsim,
      `${summary} — blended SSIM below ${blendedSsimFloor}`,
    ).toBeGreaterThanOrEqual(blendedSsimFloor);
    expect(
      blendedDelta.p999,
      `${summary} — blended p99.9 channel Δ above ${p999Ceiling}`,
    ).toBeLessThanOrEqual(p999Ceiling);
    expect(warpedSsim, `${summary} — warped SSIM below ${warpedSsimFloor}`).toBeGreaterThanOrEqual(
      warpedSsimFloor,
    );
    expect(
      warpedDelta.p999,
      `${summary} — warped p99.9 channel Δ above ${p999Ceiling}`,
    ).toBeLessThanOrEqual(p999Ceiling);
  });
}

type ReferenceUrls = {
  engineBlendedUrl: string;
  gpuBlendedUrl: string;
  engineWarpedUrl: string;
  gpuWarpedUrl: string;
};

async function saveDataUrlPng(page: Page, filePath: string, dataUrl: string): Promise<void> {
  fs.mkdirSync(path.dirname(filePath), { recursive: true });
  fs.writeFileSync(
    filePath,
    Buffer.from(dataUrl.replace(/^data:image\/png;base64,/, ""), "base64"),
  );
}

/** Compose engine-vs-GPU pairs into one PNG (top: blended, bottom: warped). */
async function writeSideBySide(
  page: Page,
  caseName: string,
  args: ReferenceUrls & { blendedSsim: number; warpedSsim: number },
): Promise<void> {
  const dataUrl = await page.evaluate(async (args) => {
    const load = async (src: string): Promise<HTMLImageElement> => {
      const img = new Image();
      await new Promise((resolve, reject) => {
        img.onload = resolve;
        img.onerror = reject;
        img.src = src;
      });
      return img;
    };
    const [engineBlended, gpuBlended, engineWarped, gpuWarped] = await Promise.all([
      load(args.engineBlendedUrl),
      load(args.gpuBlendedUrl),
      load(args.engineWarpedUrl),
      load(args.gpuWarpedUrl),
    ]);
    const w = engineBlended.naturalWidth;
    const h = engineBlended.naturalHeight;
    const canvas = document.createElement("canvas");
    canvas.width = w * 2 + 8;
    canvas.height = h * 2 + 8;
    const ctx = canvas.getContext("2d");
    if (!ctx) throw new Error("no 2d context");
    ctx.fillStyle = "#202020";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    // Top row: blended (engine | GPU). Bottom row: warped ref (engine | GPU).
    ctx.drawImage(engineBlended, 0, 0);
    ctx.drawImage(gpuBlended, w + 8, 0);
    ctx.drawImage(engineWarped, 0, h + 8);
    ctx.drawImage(gpuWarped, w + 8, h + 8);
    ctx.fillStyle = "#ffffff";
    ctx.font = "11px monospace";
    ctx.fillText(`blended engine | GPU ssim=${args.blendedSsim.toFixed(5)}`, 4, h - 4);
    ctx.fillText(`warped engine | GPU ssim=${args.warpedSsim.toFixed(5)}`, 4, canvas.height - 4);
    return canvas.toDataURL("image/png");
  }, args);
  await saveDataUrlPng(page, path.join(EVIDENCE_DIR, `side-by-side-${caseName}.png`), dataUrl);
}

/** Amplified per-pixel RGB delta maps (top: blended, bottom: warped), ×8. */
async function writeDiffMaps(page: Page, caseName: string, args: ReferenceUrls): Promise<void> {
  const dataUrl = await page.evaluate(async (args) => {
    const decode = async (src: string): Promise<ImageData> => {
      const img = new Image();
      await new Promise((resolve, reject) => {
        img.onload = resolve;
        img.onerror = reject;
        img.src = src;
      });
      const canvas = document.createElement("canvas");
      canvas.width = img.naturalWidth;
      canvas.height = img.naturalHeight;
      const ctx = canvas.getContext("2d", { willReadFrequently: true });
      if (!ctx) throw new Error("no 2d context");
      ctx.drawImage(img, 0, 0);
      return ctx.getImageData(0, 0, canvas.width, canvas.height);
    };
    const [engineBlended, gpuBlended, engineWarped, gpuWarped] = await Promise.all([
      decode(args.engineBlendedUrl),
      decode(args.gpuBlendedUrl),
      decode(args.engineWarpedUrl),
      decode(args.gpuWarpedUrl),
    ]);
    const output = document.createElement("canvas");
    output.width = engineBlended.width;
    output.height = engineBlended.height * 2 + 8;
    const outCtx = output.getContext("2d");
    if (!outCtx) throw new Error("no 2d context");
    const drawDiff = (a: ImageData, b: ImageData, offsetY: number): void => {
      const map = document.createElement("canvas");
      map.width = a.width;
      map.height = a.height;
      const mapCtx = map.getContext("2d");
      if (!mapCtx) throw new Error("no 2d context");
      const amplified = mapCtx.createImageData(a.width, a.height);
      for (let p = 0; p < a.width * a.height; p++) {
        const base = p * 4;
        amplified.data[base] = Math.min(255, Math.abs(a.data[base] - b.data[base]) * 8);
        amplified.data[base + 1] = Math.min(255, Math.abs(a.data[base + 1] - b.data[base + 1]) * 8);
        amplified.data[base + 2] = Math.min(255, Math.abs(a.data[base + 2] - b.data[base + 2]) * 8);
        amplified.data[base + 3] = 255;
      }
      mapCtx.putImageData(amplified, 0, 0);
      outCtx.drawImage(map, 0, offsetY);
    };
    drawDiff(engineBlended, gpuBlended, 0);
    drawDiff(engineWarped, gpuWarped, engineBlended.height + 8);
    return output.toDataURL("image/png");
  }, args);
  await saveDataUrlPng(page, path.join(EVIDENCE_DIR, `diff-${caseName}.png`), dataUrl);
}
