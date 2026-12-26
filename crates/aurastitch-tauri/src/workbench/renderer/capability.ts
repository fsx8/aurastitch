/**
 * Capability probe: WebGL2 + float render targets
 * → live renderer; anything else → compat mode (engine-frame pipeline).
 * The probe outcome is surfaced to diagnostics via the same answer the PE
 * status chip renders.
 */

export type RendererCapability =
  | { mode: "webgl2"; renderer: string }
  | { mode: "compat"; reason: string };

let cached: RendererCapability | undefined;

/** Probe (and memoize) the WebGL2 capability of this environment. */
export function probeRendererCapability(
  canvasFactory: () => HTMLCanvasElement | null = () =>
    typeof document === "undefined" ? null : document.createElement("canvas"),
): RendererCapability {
  if (cached !== undefined) return cached;
  cached = probeUncached(canvasFactory);
  return cached;
}

/** Test hook: clear the memoized probe result. */
export function resetRendererCapabilityCache(): void {
  cached = undefined;
}

function probeUncached(canvasFactory: () => HTMLCanvasElement | null): RendererCapability {
  const canvas = canvasFactory();
  if (!canvas) {
    return { mode: "compat", reason: "no canvas available" };
  }
  let gl: WebGL2RenderingContext | null = null;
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
    // jsdom and hardened browsers may throw instead of returning null.
    return { mode: "compat", reason: "WebGL2 unavailable" };
  }
  if (!gl) {
    return { mode: "compat", reason: "WebGL2 unavailable" };
  }
  // The blended mode accumulates into RGBA16F — requires color-buffer-float.
  const floatRt = gl.getExtension("EXT_color_buffer_float");
  const rendererInfo = gl.getExtension("WEBGL_debug_renderer_info");
  const renderer =
    rendererInfo && floatRt
      ? String(gl.getParameter(rendererInfo.UNMASKED_RENDERER_WEBGL) ?? "webgl2")
      : "webgl2";
  const lose = gl.getExtension("WEBGL_lose_context");
  lose?.loseContext();
  if (!floatRt) {
    return { mode: "compat", reason: "EXT_color_buffer_float unavailable" };
  }
  return { mode: "webgl2", renderer };
}

/**
 * Whether the current environment is a DOM environment with real WebGL2
 * semantics (used by tests to assert the compat degradation path without
 * asserting on jsdom's missing GL).
 */
export function hasDomCanvas(): boolean {
  return typeof document !== "undefined" && typeof document.createElement === "function";
}
