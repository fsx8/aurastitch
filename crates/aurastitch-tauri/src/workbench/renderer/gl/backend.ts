/**
 * WebGL2 backend: context wrapper, program cache,
 * the RGBA16F accumulation target (EXT_color_buffer_float), and the state
 * the passes need. Deliberately tiny — the pass logic lives in Renderer.
 */

import { DISPLAY_FRAGMENT, FULLSCREEN_VERTEX, SAMPLE_FRAGMENT } from "./shaders";

export type WebGL2 = WebGL2RenderingContext;

function compile(gl: WebGL2, type: number, source: string): WebGLShader {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("shader allocation failed");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const log = gl.getShaderInfoLog(shader) ?? "unknown";
    gl.deleteShader(shader);
    throw new Error(`shader compile failed: ${log}`);
  }
  return shader;
}

export class GlProgram {
  readonly program: WebGLProgram;
  private locations = new Map<string, WebGLUniformLocation | null>();

  constructor(
    private gl: WebGL2,
    fragmentSource: string,
  ) {
    const vs = compile(gl, gl.VERTEX_SHADER, FULLSCREEN_VERTEX);
    const fs = compile(gl, gl.FRAGMENT_SHADER, fragmentSource);
    const program = gl.createProgram();
    if (!program) throw new Error("program allocation failed");
    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      const log = gl.getProgramInfoLog(program) ?? "unknown";
      gl.deleteProgram(program);
      throw new Error(`program link failed: ${log}`);
    }
    this.program = program;
  }

  use(): void {
    this.gl.useProgram(this.program);
  }

  loc(name: string): WebGLUniformLocation | null {
    if (!this.locations.has(name)) {
      this.locations.set(name, this.gl.getUniformLocation(this.program, name));
    }
    return this.locations.get(name) ?? null;
  }
}

/** Projection ordinals — MUST match the switch in SAMPLE_FRAGMENT. */
export const PROJECTION_ORDINAL: Record<string, number> = {
  spherical: 0,
  cylindrical: 1,
  mercator: 2,
  transverse_equirectangular: 3,
  transverse_cylindrical: 4,
  transverse_mercator: 5,
  rectilinear: 6,
  circular_fisheye: 7,
  fullframe_fisheye: 8,
  vedutismo: 9,
  transverse_vedutismo: 10,
  stereographic: 11,
  stereographic_down: 12,
};

/** Column-major mat3 upload of a row-major rotation: GLSL then computes
 * `M * v` == `Rᵀ * v` (the engine's transposed application convention). */
export function uploadMat3Rot(
  gl: WebGL2,
  loc: WebGLUniformLocation | null,
  rows: number[][],
): void {
  if (!loc) return;
  // Row-major R → column-major buffer of Rᵀ equals [R flattened row-major]
  // reinterpreted... concretely: GLSL mat3 columns = R rows → M = Rᵀ.
  gl.uniformMatrix3fv(
    loc,
    false,
    new Float32Array([
      rows[0][0],
      rows[0][1],
      rows[0][2],
      rows[1][0],
      rows[1][1],
      rows[1][2],
      rows[2][0],
      rows[2][1],
      rows[2][2],
    ]),
  );
}

export class GlBackend {
  readonly gl: WebGL2;
  readonly sampleProgram: GlProgram;
  readonly displayProgram: GlProgram;
  private accumTex: WebGLTexture | null = null;
  private accumFbo: WebGLFramebuffer | null = null;
  private accumSize: [number, number] = [0, 0];

  constructor(canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl2", {
      alpha: true,
      antialias: false,
      depth: true,
      premultipliedAlpha: true,
      preserveDrawingBuffer: false,
      powerPreference: "low-power",
    });
    if (!gl) throw new Error("WebGL2 unavailable");
    if (!gl.getExtension("EXT_color_buffer_float")) {
      throw new Error("EXT_color_buffer_float unavailable");
    }
    this.gl = gl;
    this.sampleProgram = new GlProgram(gl, SAMPLE_FRAGMENT);
    this.displayProgram = new GlProgram(gl, DISPLAY_FRAGMENT);
  }

  /** (Re)create the accumulation target at the given canvas size. */
  ensureAccum(width: number, height: number): void {
    const gl = this.gl;
    if (this.accumFbo && this.accumSize[0] === width && this.accumSize[1] === height) return;
    this.releaseAccum();
    const tex = gl.createTexture();
    const fbo = gl.createFramebuffer();
    if (!tex || !fbo) throw new Error("accum allocation failed");
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, width, height, 0, gl.RGBA, gl.HALF_FLOAT, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, tex, 0);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    this.accumTex = tex;
    this.accumFbo = fbo;
    this.accumSize = [width, height];
  }

  bindAccumForDraw(): void {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.accumFbo);
  }

  clearAccum(): void {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.accumFbo);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
  }

  bindAccumForSample(unit: number): void {
    const gl = this.gl;
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, this.accumTex);
  }

  private releaseAccum(): void {
    const gl = this.gl;
    if (this.accumTex) gl.deleteTexture(this.accumTex);
    if (this.accumFbo) gl.deleteFramebuffer(this.accumFbo);
    this.accumTex = null;
    this.accumFbo = null;
    this.accumSize = [0, 0];
  }

  dispose(): void {
    this.releaseAccum();
  }
}
