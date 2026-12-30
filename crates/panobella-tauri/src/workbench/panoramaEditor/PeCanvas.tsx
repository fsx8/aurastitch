/**
 * PE canvas: mounts the live WebGL2 renderer (or the compat
 * engine-frame fallback), forwards pointer events into the engine, and syncs
 * the imperative overlay layer. React discipline:
 * the component re-renders ONLY on settled prop changes — never per
 * pointermove (the R-2 instrumented test asserts this). View-local
 * transforms reach the DOM imperatively (refs), not through React state.
 *
 * The canvas additionally hosts the live photometric
 * preview stages (`photometricPreview.ts`) — white balance + tone-map deltas
 * computed frontend-only over the decoded `editor_render_preview` frame and
 * drawn into the `pe-processed-frame` canvas layer (same slot as the settle
 * frame; hidden whenever the pending delta is identity, so the raw preview
 * shows through unchanged and the decoded cache is never mutated).
 */

import React from "react";
import type { PhotometricSettingsV1, ProjectStateResponse } from "../../app/types";
import { appPreviewImage, revokePreviewUrl } from "../../runtime";
import { probeRendererCapability } from "../renderer/capability";
import { seamMapIsValid, type DisplayMode } from "../renderer/core/Scene";
import type { RenderExtras } from "../renderer/interop";
import {
  PeEngine,
  type CropRect,
  type PeSettledState,
  type PeTool,
  type PhotoPose,
  type StageFraming,
} from "../renderer/PeEngine";
import { PeOverlayRenderer, type OverlayData } from "../renderer/PeOverlays";
import {
  applyPhotometricStages,
  computeStageSpec,
  stageStateFromProject,
  stageStateIsActive,
  type StageBase,
} from "./photometricPreview";
import { beginPreviewRender, endPreviewRender } from "./previewRenderStatus";
import type { SeamStroke } from "./seam/seamTool";

/** Decoded `editor_render_preview` pixels plus the settings snapshot the
 * frame was rendered with (the delta base). `src` is read-only — the stage
 * application writes into `scratch` only. */
type DecodedPreviewFrame = {
  src: Uint8ClampedArray<ArrayBuffer>;
  scratch: Uint8ClampedArray<ArrayBuffer>;
  width: number;
  height: number;
  base: StageBase;
  /** Every second pixel, enough while a slider moves. */
  half?: Omit<DecodedPreviewFrame, "half" | "base">;
};

export type PeCanvasProps = {
  projectState: ProjectStateResponse | null;
  extras: RenderExtras | null;
  displayMode: DisplayMode;
  exposureScale: number;
  hiddenImageIds: Set<number> | null;
  tool: PeTool;
  overlay: Omit<OverlayData, "project">;
  cropEditable: boolean;
  /** Fits the crop (and its surroundings) into the element in true
   * proportions, engine frame included. Without it the whole base canvas fills
   * the element. */
  framing?: StageFraming | null;
  /** Whether the engine may render the finished picture; off while the photos
   * have no valid positions. On by default. */
  engineFrames?: boolean;
  /** Runs after every drawn frame, outside React: place what lies over the
   * picture here. */
  onStageDraw?: (engine: PeEngine) => void;
  /** Commits (debounced inside the engine). */
  onPoseCommit: (imageId: number, yawDeg: number, pitchDeg: number, rollDeg: number) => void;
  onGlobalRotationCommit: (
    yawDeg: number,
    pitchDeg: number,
    rollDeg: number,
  ) => Promise<void> | void;
  onCropCommit: (rect: CropRect | null) => Promise<void> | void;
  onRectHfovCommit: (hfovDeg: number) => void;
  /** Photos tool: a click on a photo, or beside all of them. */
  onPhotoPick?: (id: number | null, add: boolean) => void;
  /** Photos tool: photos were dragged to new places. */
  onPhotosMoved?: (poses: PhotoPose[]) => Promise<void> | void;
  /** Color sampler pick (output uv; the sampler tool's click). */
  onSamplePick?: (u: number, v: number) => void;
  /** Seam-tool paint state (ADR-0032): present only while the guard
   * allows painting; drives the engine's stroke gesture. */
  seamTool?: { imageId: number; erase: boolean; radius: number } | null;
  /** Merged photometric carrying the in-flight slider draft (WB /
   * tonemap coalescing). When present, the live photometric preview applies
   * the draft delta instead of the committed settings; cleared when the
   * committed project state lands. */
  photometricDraft?: PhotometricSettingsV1 | null;
  /** Like `photometricDraft`, but drawn at once and without a render of React.
   * Called with the function that draws; returns how to disconnect. */
  connectDraft?: (show: (draft: PhotometricSettingsV1 | null) => void) => () => void;
  /** Committed on pointer-up (ONE callback per stroke). */
  onSeamStrokeCommit?: (stroke: SeamStroke) => void;
  /** Tinted constraint raster overlay (from `seam_constraint_get_overlay`). */
  constraintOverlay?: { url: string; width: number; height: number } | null;
  /** Bump to request one settle frame after a semantic edit (re-solve
   * visibility: the re-solved seam arrives through this engine frame). */
  settleRequestToken?: number;
  /** Fired when the requested settle frame landed (or failed — the
   * re-solve indicator clears either way). */
  onSettleFrameSettled?: () => void;
  onSettledChange?: (settled: PeSettledState) => void;
  onCapability?: (mode: "webgl2" | "compat", reason?: string) => void;
  /** Test seam: the engine instance for instrumentation. */
  engineRef?: (engine: PeEngine | null) => void;
  /** Lies over the picture. The canvas gets every event it does not stop. */
  children?: React.ReactNode;
};

function halfOf(frame: DecodedPreviewFrame): NonNullable<DecodedPreviewFrame["half"]> {
  const width = Math.max(1, frame.width >> 1);
  const height = Math.max(1, frame.height >> 1);
  const from = new Uint32Array(frame.src.buffer);
  const src = new Uint8ClampedArray(width * height * 4);
  const to = new Uint32Array(src.buffer);
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) to[y * width + x] = from[y * 2 * frame.width + x * 2];
  }
  return { src, scratch: new Uint8ClampedArray(src.length), width, height };
}

export function PeCanvas(props: PeCanvasProps) {
  const canvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const svgRef = React.useRef<SVGSVGElement | null>(null);
  const compatImgRef = React.useRef<HTMLImageElement | null>(null);
  const frameHostRef = React.useRef<HTMLDivElement | null>(null);
  const engineRef = React.useRef<PeEngine | null>(null);
  const overlaysRef = React.useRef<PeOverlayRenderer | null>(null);
  const capabilityRef = React.useRef<"webgl2" | "compat" | null>(null);
  const settleUrlRef = React.useRef<string | null>(null);
  const settleFadeTimerRef = React.useRef<number | null>(null);
  const fadingUrlRef = React.useRef<string | null>(null);
  // Compat path: debounced latest-wins engine frames (§10).
  const compatTimerRef = React.useRef<number | null>(null);
  const previewGenerationRef = React.useRef(0);
  const previewMountedRef = React.useRef(false);
  const previewRunningRef = React.useRef(false);
  const previewQueuedRef = React.useRef<{ generation: number; mode: "webgl2" | "compat" } | null>(
    null,
  );
  const runQueuedPreviewRef = React.useRef<() => void>(() => {});
  // Live photometric stages: the decoded preview frame cache
  // (never mutated) + the processed overlay canvas + one-decode-attempt-per-
  // frame bookkeeping (hosts without a 2D backend decode nothing — the
  // overlay stays inert instead of refetching per sidebar edit).
  const photometricCanvasRef = React.useRef<HTMLCanvasElement | null>(null);
  const decodedFrameRef = React.useRef<DecodedPreviewFrame | null>(null);
  const decodeAttemptedUrlRef = React.useRef<string | null>(null);
  // Fitted stage: the crop (base pixels) that the shown engine frame covers.
  const frameCropRef = React.useRef<CropRect | null>(null);

  const [rendererMode, setRendererMode] = React.useState<"probing" | "webgl2" | "compat">(
    "probing",
  );
  const [, forceSettled] = React.useReducer((n: number) => n + 1, 0);
  const propsRef = React.useRef(props);
  const liveDraftRef = React.useRef<PhotometricSettingsV1 | null>(null);
  // Keep the latest props readable from the engine callbacks without
  // re-creating the engine (assignment happens in an effect, not render).
  React.useEffect(() => {
    propsRef.current = props;
  });

  /**
   * Redraw the processed overlay from the cached frame. Identity
   * deltas (or no cache) hide the overlay — the unmodified preview shows
   * through and nothing below is mutated.
   */
  const redrawPhotometricPreview = React.useCallback((): void => {
    const canvas = photometricCanvasRef.current;
    const cache = decodedFrameRef.current;
    if (!canvas) return;
    let show = false;
    const project = propsRef.current.projectState?.project ?? null;
    if (canvas && cache && project) {
      // The in-flight slider draft (merged photometric) takes precedence
      // over the committed settings so a coalesced drag still previews live.
      const photometric =
        liveDraftRef.current ?? propsRef.current.photometricDraft ?? project.photometric;
      const spec = computeStageSpec(
        stageStateFromProject(photometric, project.editor_ui.post_process?.preview_mode),
        cache.base,
        propsRef.current.exposureScale,
      );
      if (spec) {
        const coarse = liveDraftRef.current !== null && cache.width > 1400;
        const pixels = coarse ? (cache.half ??= halfOf(cache)) : cache;
        const { width, height, scratch } = pixels;
        applyPhotometricStages(pixels.src, scratch, width, height, spec);
        const ctx = canvas.getContext("2d");
        if (ctx) {
          if (canvas.width !== width) canvas.width = width;
          if (canvas.height !== height) canvas.height = height;
          ctx.putImageData(new ImageData(scratch, width, height), 0, 0);
          show = true;
        }
      }
    }
    canvas.style.opacity = show ? "1" : "0";
  }, []);

  /**
   * Decode one preview frame URL into the pixel cache (Image + scratch 2D
   * canvas, best-effort — hosts without a 2D backend, like jsdom, decode
   * nothing and the overlay stays inert). The decoded pixels are the immutable
   * stage base; the photometric snapshot at request time is what the frame was
   * rendered with.
   */
  const decodeFrameForStages = React.useCallback(
    (url: string, base: StageBase, generation: number): void => {
      if (decodeAttemptedUrlRef.current === url) return;
      decodeAttemptedUrlRef.current = url;
      const image = new Image();
      image.onload = () => {
        if (
          !previewMountedRef.current ||
          previewGenerationRef.current !== generation ||
          settleUrlRef.current !== url
        )
          return;
        try {
          const w = image.naturalWidth;
          const h = image.naturalHeight;
          if (w <= 0 || h <= 0) return;
          const scratchCanvas = document.createElement("canvas");
          scratchCanvas.width = w;
          scratchCanvas.height = h;
          const ctx = scratchCanvas.getContext("2d", { willReadFrequently: true });
          if (!ctx) return;
          ctx.drawImage(image, 0, 0);
          const pixels = ctx.getImageData(0, 0, w, h);
          decodedFrameRef.current = {
            src: new Uint8ClampedArray(pixels.data),
            scratch: new Uint8ClampedArray(pixels.data.length),
            width: w,
            height: h,
            base,
          };
          redrawPhotometricPreview();
        } catch {
          // Decode is best-effort; the overlay stays inert.
        }
      };
      image.onerror = () => {
        // Keep the attempt marker: no retry loop per sidebar edit.
      };
      image.src = url;
    },
    [redrawPhotometricPreview],
  );

  /** Fitted stage: puts the engine frame where its crop lies in the live
   * picture. Runs with every drawn frame and touches only the DOM. */
  const placeEngineFrame = React.useCallback((): void => {
    const engine = engineRef.current;
    const canvas = canvasRef.current;
    const crop = frameCropRef.current;
    if (!engine || !canvas || !crop || !propsRef.current.framing) return;
    const { baseW, baseH } = engine.scene.view;
    const [u0, v0] = engine.viewModel.baseToStageUv(crop.x / baseW, crop.y / baseH);
    const [u1, v1] = engine.viewModel.baseToStageUv(
      (crop.x + crop.width) / baseW,
      (crop.y + crop.height) / baseH,
    );
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    for (const layer of [
      frameHostRef.current,
      photometricCanvasRef.current,
      compatImgRef.current,
    ]) {
      if (!layer) continue;
      layer.style.left = `${u0 * w}px`;
      layer.style.top = `${v0 * h}px`;
      layer.style.width = `${(u1 - u0) * w}px`;
      layer.style.height = `${(v1 - v0) * h}px`;
    }
  }, []);

  // The backend cannot cancel a stitch and uses try_lock. Serialize requests
  // and retain only the newest waiting frame.
  React.useEffect(() => {
    runQueuedPreviewRef.current = () => {
      if (previewRunningRef.current || !previewMountedRef.current) return;
      const job = previewQueuedRef.current;
      previewQueuedRef.current = null;
      if (!job || job.generation !== previewGenerationRef.current) return;
      if (job.mode === "webgl2" && !engineRef.current?.engineFrameFits) {
        propsRef.current.onSettleFrameSettled?.();
        return;
      }
      previewRunningRef.current = true;
      const project = propsRef.current.projectState?.project ?? null;
      const base: StageBase = project
        ? stageStateFromProject(project.photometric, project.editor_ui.post_process?.preview_mode)
        : { wb: { kelvin: 5500, tint: 0 }, tm: null };
      const editor = project?.editor;
      const frameCrop: CropRect | null = editor
        ? (editor.crop_rect ?? {
            x: 0,
            y: 0,
            width: editor.output_width,
            height: editor.output_height,
          })
        : null;
      beginPreviewRender();
      void (async () => {
        let errorMessage: string | undefined;
        try {
          const frame = await appPreviewImage<{ width: number; height: number }>(
            "editor_render_preview",
            { max_dimension: 2048 },
          );
          const current =
            previewMountedRef.current &&
            job.generation === previewGenerationRef.current &&
            capabilityRef.current === job.mode &&
            (job.mode !== "webgl2" || engineRef.current?.engineFrameFits);
          const host = frameHostRef.current;
          const img = compatImgRef.current;
          if (!current || (job.mode === "webgl2" ? !host : !img)) {
            revokePreviewUrl(frame.url);
            return;
          }
          const previous = settleUrlRef.current;
          settleUrlRef.current = frame.url;
          frameCropRef.current = frameCrop;
          placeEngineFrame();
          if (job.mode === "compat") img!.src = frame.url;
          else {
            host!.style.backgroundImage = `url("${frame.url}")`;
            host!.style.opacity = "1";
          }
          if (previous && previous !== frame.url) revokePreviewUrl(previous);
          decodeFrameForStages(frame.url, base, job.generation);
        } catch (error) {
          if (job.generation === previewGenerationRef.current) {
            errorMessage = error instanceof Error ? error.message : String(error);
          }
        } finally {
          endPreviewRender(errorMessage);
          previewRunningRef.current = false;
          if (previewMountedRef.current && job.generation === previewGenerationRef.current) {
            propsRef.current.onSettleFrameSettled?.();
          }
          runQueuedPreviewRef.current();
        }
      })();
    };
  });

  const fetchCompatFrame = React.useCallback(() => {
    if (capabilityRef.current !== "compat" || propsRef.current.engineFrames === false) return;
    const generation = ++previewGenerationRef.current;
    if (compatTimerRef.current !== null) window.clearTimeout(compatTimerRef.current);
    compatTimerRef.current = window.setTimeout(() => {
      compatTimerRef.current = null;
      if (
        !previewMountedRef.current ||
        generation !== previewGenerationRef.current ||
        capabilityRef.current !== "compat"
      )
        return;
      previewQueuedRef.current = { generation, mode: "compat" };
      runQueuedPreviewRef.current();
    }, 250);
  }, []);

  const fetchSettleFrame = React.useCallback((): void => {
    if (propsRef.current.engineFrames === false) return;
    if (capabilityRef.current !== "webgl2") {
      fetchCompatFrame();
      return;
    }
    const generation = ++previewGenerationRef.current;
    if (!engineRef.current?.engineFrameFits) {
      propsRef.current.onSettleFrameSettled?.();
      return;
    }
    previewQueuedRef.current = { generation, mode: "webgl2" };
    runQueuedPreviewRef.current();
  }, [fetchCompatFrame]);

  /** One engine settle frame when photometric previewing starts
   * without a decoded cache (the same settle machinery as gestures/E3; the
   * edits themselves never round-trip — they redraw from the cache). */
  const requestFrameForStages = React.useCallback((): void => {
    const project = propsRef.current.projectState?.project ?? null;
    if (!project) return;
    if (
      decodedFrameRef.current === null &&
      decodeAttemptedUrlRef.current === null &&
      stageStateIsActive(
        stageStateFromProject(project.photometric, project.editor_ui.post_process?.preview_mode),
      )
    ) {
      fetchSettleFrame();
    }
  }, [fetchSettleFrame]);

  // Settled photometric/display-exposure changes redraw the
  // processed overlay from the decoded cache (frontend-only; no engine
  // round-trip per edit). Also lazily requests ONE settle frame when preview
  // processing is active but no frame was decoded yet (fresh webgl2 session).
  // In-flight slider drafts redraw through the same overlay.
  React.useEffect(() => {
    // The project now has what the slider showed.
    liveDraftRef.current = null;
    redrawPhotometricPreview();
    requestFrameForStages();
  }, [
    props.projectState,
    props.exposureScale,
    props.photometricDraft,
    redrawPhotometricPreview,
    requestFrameForStages,
  ]);

  const { connectDraft } = props;
  React.useEffect(
    () =>
      connectDraft?.((draft) => {
        liveDraftRef.current = draft;
        redrawPhotometricPreview();
      }),
    [connectDraft, redrawPhotometricPreview],
  );

  // Engine lifecycle (mount once; capabilities probed here).
  React.useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    previewMountedRef.current = true;
    const generationRef = previewGenerationRef;
    // Probe on a detached canvas (the probe discards the context it creates —
    // probing on `canvas` would loseContext() the very context we mount with).
    const capability = probeRendererCapability();
    capabilityRef.current = capability.mode;
    propsRef.current.onCapability?.(
      capability.mode,
      capability.mode === "compat" ? capability.reason : undefined,
    );
    let gl: WebGL2RenderingContext | null = null;
    if (capability.mode === "webgl2") {
      try {
        gl = canvas.getContext("webgl2", {
          alpha: true,
          antialias: false,
          depth: true,
          premultipliedAlpha: true,
          preserveDrawingBuffer: false,
          powerPreference: "low-power",
        });
      } catch {
        gl = null;
      }
      if (!gl || gl.isContextLost()) {
        gl = null;
        capabilityRef.current = "compat";
      }
    }
    setRendererMode(capabilityRef.current);
    const engine = new PeEngine({
      onPoseCommit: (id, y, p, r) => propsRef.current.onPoseCommit(id, y, p, r),
      onGlobalRotationCommit: (y, p, r) => propsRef.current.onGlobalRotationCommit(y, p, r),
      onCropCommit: (rect) => propsRef.current.onCropCommit(rect),
      onRectHfovCommit: (hfov) => propsRef.current.onRectHfovCommit(hfov),
      onPhotoPick: (id, add) => propsRef.current.onPhotoPick?.(id, add),
      onPhotosMoved: (poses) => propsRef.current.onPhotosMoved?.(poses),
      onSamplePick: (u, v) => propsRef.current.onSamplePick?.(u, v),
      onSeamStrokeCommit: (stroke) => propsRef.current.onSeamStrokeCommit?.(stroke),
      onSettledChange: (settled) => {
        propsRef.current.onSettledChange?.(settled);
        forceSettled();
      },
      onLiveFrame: () => {
        ++previewGenerationRef.current;
        // A live frame was requested: yield the frozen settle overlay so the
        // live render is visible again (design §8 cross-dissolve, both ways).
        const host = frameHostRef.current;
        if (host && host.style.opacity !== "0") {
          host.style.opacity = "0";
          const url = settleUrlRef.current;
          if (url) {
            settleUrlRef.current = null;
            // Keep the image until the CSS fade-out (350ms) finished, then
            // release the blob.
            if (settleFadeTimerRef.current !== null) {
              window.clearTimeout(settleFadeTimerRef.current);
              if (fadingUrlRef.current) revokePreviewUrl(fadingUrlRef.current);
            }
            fadingUrlRef.current = url;
            settleFadeTimerRef.current = window.setTimeout(() => {
              settleFadeTimerRef.current = null;
              fadingUrlRef.current = null;
              const settled = frameHostRef.current;
              if (settled && !settleUrlRef.current) settled.style.backgroundImage = "";
              revokePreviewUrl(url);
            }, 450);
          }
        }
        // The processed overlay rides the settle-frame slot — it
        // yields to the live render exactly like the settle frame does.
        const processed = photometricCanvasRef.current;
        if (processed) processed.style.opacity = "0";
      },
      onContextLost: () => {
        capabilityRef.current = "compat";
        setRendererMode("compat");
        propsRef.current.onCapability?.("compat", "webglcontextlost");
        forceSettled();
        fetchCompatFrame();
      },
      onContextRestored: () => {
        ++previewGenerationRef.current;
        // The engine rebuilt its backend + texture cache; the live path is
        // sound again.
        capabilityRef.current = "webgl2";
        setRendererMode("webgl2");
        propsRef.current.onCapability?.("webgl2", "webglcontextrestored");
        forceSettled();
      },
      onSettleFrame: () => {
        fetchSettleFrame();
      },
    });
    engine.attach(canvas, gl);
    engineRef.current = engine;
    engine.setFraming(propsRef.current.framing ?? null);
    propsRef.current.engineRef?.(engine);
    if (gl) {
      const overlays = new PeOverlayRenderer();
      const svg = svgRef.current;
      if (svg) overlays.attach(svg);
      overlaysRef.current = overlays;
      if (engine.renderer) {
        engine.renderer.onAfterDraw = () => {
          const p = propsRef.current;
          const overlayData: OverlayData = {
            ...p.overlay,
            cropEditable: p.cropEditable,
            hasSeamMap: seamMapIsValid(engine.scene.seamLabels),
            project: p.projectState?.project ?? null,
            constraintOverlay: p.constraintOverlay ?? null,
            pendingSeamStroke: engine.activeSeamStroke,
          };
          overlays.render(engine, overlayData);
          placeEngineFrame();
          p.onStageDraw?.(engine);
        };
      }
    } else {
      fetchCompatFrame();
    }
    // Initial sync + frame.
    engine.syncProject(
      propsRef.current.projectState,
      propsRef.current.extras,
      propsRef.current.hiddenImageIds,
    );
    return () => {
      previewMountedRef.current = false;
      ++generationRef.current;
      previewQueuedRef.current = null;
      if (compatTimerRef.current !== null) {
        window.clearTimeout(compatTimerRef.current);
        compatTimerRef.current = null;
      }
      propsRef.current.engineRef?.(null);
      engine.dispose();
      overlaysRef.current?.detach();
      overlaysRef.current = null;
      engineRef.current = null;
      if (settleFadeTimerRef.current !== null) {
        window.clearTimeout(settleFadeTimerRef.current);
        settleFadeTimerRef.current = null;
      }
      if (fadingUrlRef.current) {
        revokePreviewUrl(fadingUrlRef.current);
        fadingUrlRef.current = null;
      }
      if (settleUrlRef.current) {
        revokePreviewUrl(settleUrlRef.current);
        settleUrlRef.current = null;
      }
    };
    // The engine lives for the component lifetime; callbacks read latest
    // props through propsRef. fetchCompatFrame/fetchSettleFrame are stable
    // (ref-only deps), so this still mounts exactly once.
  }, [fetchCompatFrame, fetchSettleFrame, placeEngineFrame]);

  React.useEffect(() => {
    engineRef.current?.setFraming(props.framing ?? null);
  }, [props.framing]);

  // Settled prop sync (project state, mode, exposure, layers).
  React.useEffect(() => {
    engineRef.current?.syncProject(props.projectState, props.extras, props.hiddenImageIds);
  }, [props.projectState, props.extras, props.hiddenImageIds]);
  // Not on new extras: they are read after each finished frame, and the frame
  // already contains them, so asking for another one would never end.
  React.useEffect(() => {
    fetchCompatFrame();
  }, [props.projectState, props.hiddenImageIds, fetchCompatFrame]);

  // Re-solve visibility: a settleRequestToken bump fetches one settle
  // frame (which carries the re-solved seam) and reports back when it lands.
  const lastSettleTokenRef = React.useRef<number>(0);
  React.useEffect(() => {
    if (
      props.settleRequestToken === undefined ||
      props.settleRequestToken === lastSettleTokenRef.current
    ) {
      return;
    }
    lastSettleTokenRef.current = props.settleRequestToken;
    fetchSettleFrame();
  }, [props.settleRequestToken, fetchSettleFrame]);
  React.useEffect(() => {
    engineRef.current?.setDisplayMode(props.displayMode);
  }, [props.displayMode]);
  React.useEffect(() => {
    engineRef.current?.setExposureScale(props.exposureScale);
  }, [props.exposureScale]);

  // Compat mode: the view-local transform applies to the engine-frame <img>
  // imperatively (CSS transform), refreshed on a low-rate rAF loop so drags
  // track the pointer without touching React state.
  React.useEffect(() => {
    if (rendererMode !== "compat") return;
    let raf = 0;
    let last = "";
    const tick = () => {
      const engine = engineRef.current;
      const img = compatImgRef.current;
      if (engine && propsRef.current.framing) {
        engine.updateFit();
        placeEngineFrame();
        propsRef.current.onStageDraw?.(engine);
      } else if (engine && img) {
        const vm = engine.viewModel;
        const next = `translate(${(vm.panU * 100).toFixed(3)}%, ${(vm.panV * 100).toFixed(3)}%) scale(${vm.zoom.toFixed(4)}) rotate(${vm.rollDeg.toFixed(3)}deg)`;
        if (next !== last) {
          last = next;
          img.style.transform = next;
        }
      }
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [rendererMode, placeEngineFrame]);

  // Fitted stage: the wheel zooms at the pointer, two fingers move the picture.
  // React's wheel listeners are passive, and the page must not scroll.
  const fitted = Boolean(props.framing);
  React.useEffect(() => {
    const canvas = canvasRef.current;
    const host = canvas?.parentElement;
    if (!canvas || !host || !fitted) return;
    const wheel = (event: WheelEvent) => {
      const engine = engineRef.current;
      if (!engine) return;
      event.preventDefault();
      const lines = event.deltaMode === 1 ? 16 : 1;
      const wheelNotch = event.deltaX === 0 && Math.abs(event.deltaY) >= 100;
      if (event.ctrlKey || event.metaKey || wheelNotch || event.deltaMode === 1) {
        const rect = canvas.getBoundingClientRect();
        const speed = event.ctrlKey ? 0.01 : 0.002;
        const step = Math.min(0.4, Math.max(-0.4, -event.deltaY * lines * speed));
        engine.zoomAt(event.clientX - rect.left, event.clientY - rect.top, Math.exp(step));
      } else {
        engine.panBy(event.deltaX * lines, event.deltaY * lines);
      }
    };
    host.addEventListener("wheel", wheel, { passive: false });
    return () => host.removeEventListener("wheel", wheel);
  }, [fitted]);

  // Pointer → engine (no React state on this path).
  const toLocal = (event: React.PointerEvent | React.MouseEvent): { x: number; y: number } => {
    const rect = canvasRef.current!.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  };

  const onPointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    const engine = engineRef.current;
    if (!engine) return;
    const local = toLocal(event);
    canvasRef.current?.setPointerCapture?.(event.pointerId);
    engine.onPointerDown({
      button: event.button,
      x: local.x,
      y: local.y,
      shift: event.shiftKey || (propsRef.current.tool === "photos" && addsToSelection(event)),
      tool: propsRef.current.tool,
      cropEditable: propsRef.current.cropEditable,
      seam: propsRef.current.seamTool ?? undefined,
    });
  };
  const onPointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    const engine = engineRef.current;
    if (!engine) return;
    const local = toLocal(event);
    engine.onPointerMove(local.x, local.y);
    if (propsRef.current.framing) {
      const { tool } = propsRef.current;
      if (tool === "photos" && !engine.busy) {
        engine.hoverPhoto(engine.photoAt(local.x, local.y)?.id ?? null);
      }
      event.currentTarget.dataset.cursor = engine.cursorAt(
        local.x,
        local.y,
        tool,
        propsRef.current.cropEditable,
      );
    }
  };
  const onPointerUp = () => {
    engineRef.current?.onPointerUp();
  };
  const onDoubleClick = (event: React.MouseEvent) => {
    if (propsRef.current.framing) return;
    const local = toLocal(event);
    engineRef.current?.onDoubleClick(local.x, local.y, propsRef.current.cropEditable);
  };
  const onWheel = (event: React.WheelEvent) => {
    const engine = engineRef.current;
    if (!engine || propsRef.current.framing) return;
    event.preventDefault();
    const factor = event.deltaY < 0 ? 1.1 : 1 / 1.1;
    engine.onWheel(factor);
  };

  return (
    <div
      className="pe-canvas-host"
      data-testid="pe-canvas"
      data-pe-renderer={rendererMode}
      data-fitted={fitted ? "" : undefined}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onPointerLeave={() => engineRef.current?.hoverPhoto(null)}
      onDoubleClick={onDoubleClick}
      onWheel={onWheel}
      onContextMenu={(event) => event.preventDefault()}
    >
      <canvas ref={canvasRef} className="pe-canvas" tabIndex={-1} />
      <div ref={frameHostRef} className="pe-settle-frame" aria-hidden="true" />
      <img ref={compatImgRef} className="pe-compat-frame" alt="" data-testid="pe-compat-frame" />
      {/* Live photometric preview stages over the decoded engine
       * frame (same slot as the settle frame; hidden when the pending delta
       * is identity). */}
      <canvas
        ref={photometricCanvasRef}
        className="pe-processed-frame"
        aria-hidden="true"
        data-testid="pe-processed-frame"
      />
      <svg ref={svgRef} className="pe-overlay-svg" aria-hidden="true" />
      {props.children}
    </div>
  );
}

const addsToSelection = (event: React.PointerEvent) => event.metaKey || event.ctrlKey;
