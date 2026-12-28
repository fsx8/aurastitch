// AuraStitch Viewer Platform
// SPDX-License-Identifier: AGPL-3.0-or-later
// Source: https://github.com/fsx8/aurastitch
// - Tour support (multi-scene + hotspots)
// - Deep-zoom streaming (tile pyramid)
// - Versioned embed API + theming

const DEFAULT_TOUR_PATH = './tour.json';
const DEFAULT_CONFIG_PATH = './config.json';

function clamp(v, a, b) {
  return Math.max(a, Math.min(b, v));
}

function degToRad(d) {
  return (d * Math.PI) / 180.0;
}

function radToDeg(r) {
  return (r * 180.0) / Math.PI;
}

function wrapPi(r) {
  // Wrap to (-pi, pi]
  let x = r;
  while (x <= -Math.PI) x += 2.0 * Math.PI;
  while (x > Math.PI) x -= 2.0 * Math.PI;
  return x;
}

function wrap01(x) {
  // Wrap to [0, 1)
  let v = x;
  v = v - Math.floor(v);
  if (v >= 1.0) v = 0.0;
  if (v < 0.0) v = 0.0;
  return v;
}

function fracSigned01(x) {
  // Map to [-0.5, 0.5)
  return wrap01(x + 0.5) - 0.5;
}

function fmtOpt(n, digits) {
  if (n === null || n === undefined) return null;
  if (typeof n !== 'number' || !Number.isFinite(n)) return null;
  return n.toFixed(digits);
}

async function fetchJsonMaybe(path) {
  const res = await fetch(path, { cache: 'no-store' });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`failed to load ${path}: ${res.status}`);
  return await res.json();
}

async function fetchJson(path) {
  const res = await fetch(path, { cache: 'no-store' });
  if (!res.ok) throw new Error(`failed to load ${path}: ${res.status}`);
  return await res.json();
}

function loadImage(url) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.loading = 'eager';
    img.crossOrigin = 'anonymous';
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`failed to load image: ${url}`));
    img.src = url;
  });
}

async function promisePool(items, limit, fn) {
  const n = Math.max(1, limit | 0);
  const out = new Array(items.length);
  let i = 0;
  const workers = new Array(n).fill(0).map(async () => {
    while (true) {
      const idx = i++;
      if (idx >= items.length) return;
      out[idx] = await fn(items[idx], idx);
    }
  });
  await Promise.all(workers);
  return out;
}

function qs(root, selector) {
  if (!root) return null;
  return root.querySelector(selector);
}

function createShader(gl, type, src) {
  const sh = gl.createShader(type);
  gl.shaderSource(sh, src);
  gl.compileShader(sh);
  if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
    const msg = gl.getShaderInfoLog(sh) || 'unknown shader compile error';
    gl.deleteShader(sh);
    throw new Error(msg);
  }
  return sh;
}

function createProgram(gl, vsSrc, fsSrc) {
  const vs = createShader(gl, gl.VERTEX_SHADER, vsSrc);
  const fs = createShader(gl, gl.FRAGMENT_SHADER, fsSrc);
  const prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const msg = gl.getProgramInfoLog(prog) || 'unknown program link error';
    gl.deleteProgram(prog);
    throw new Error(msg);
  }
  return prog;
}

function createTexture(gl, unit) {
  const tex = gl.createTexture();
  gl.activeTexture(gl.TEXTURE0 + unit);
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  return tex;
}

function uploadTextureFromImage(gl, unit, img, wrapS) {
  const tex = gl.createTexture();
  const ws = wrapS === undefined ? gl.REPEAT : wrapS;
  gl.activeTexture(gl.TEXTURE0 + unit);
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, ws);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, img);
  return tex;
}

function uploadTextureFromCanvasRgba(gl, unit, canvas, wrapS) {
  const tex = gl.createTexture();
  const ws = wrapS === undefined ? gl.REPEAT : wrapS;
  gl.activeTexture(gl.TEXTURE0 + unit);
  gl.bindTexture(gl.TEXTURE_2D, tex);
  gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, ws);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, canvas);
  return tex;
}

function requestFullscreen(el) {
  if (el.requestFullscreen) return el.requestFullscreen();
  return Promise.resolve();
}

function exitFullscreen() {
  if (document.exitFullscreen) return document.exitFullscreen();
  return Promise.resolve();
}

function isFullscreen() {
  return !!document.fullscreenElement;
}

const VS_SRC = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  v_uv = (a_pos + 1.0) * 0.5;
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const FS_EQUIRECT_STREAM = `
precision highp float;
varying vec2 v_uv;

uniform sampler2D u_base;
uniform sampler2D u_win;

uniform float u_yaw;
uniform float u_pitch;
uniform float u_roll;
uniform float u_fov;
uniform vec2 u_res;

// Optional sub-rect sampling for combined stereo textures.
uniform float u_tex_u0;
uniform float u_tex_uspan;
uniform float u_tex_v0;
uniform float u_tex_vspan;

uniform float u_use_win;
uniform float u_win_uc;    // [0,1)
uniform float u_win_uspan; // (0,1]
uniform float u_win_v0;    // [0,1]
uniform float u_win_vspan; // (0,1]

vec3 rot_yaw(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(c*v.x + s*v.z, v.y, -s*v.x + c*v.z);
}
vec3 rot_pitch(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(v.x, c*v.y - s*v.z, s*v.y + c*v.z);
}
vec3 rot_roll(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(c*v.x - s*v.y, s*v.x + c*v.y, v.z);
}

float wrap01(float x) {
  return fract(x);
}

float fracSigned01(float x) {
  return wrap01(x + 0.5) - 0.5;
}

void main() {
  vec2 ndc = v_uv * 2.0 - 1.0;
  float aspect = u_res.x / max(1.0, u_res.y);
  float f = tan(u_fov * 0.5);
  // AuraStitch world convention: +Z forward, +X right, +Y up.
  vec3 dir = normalize(vec3(ndc.x * aspect * f, -ndc.y * f, 1.0));
  dir = rot_roll(dir, u_roll);
  dir = rot_pitch(dir, u_pitch);
  dir = rot_yaw(dir, u_yaw);

  float lon = atan(dir.x, dir.z);
  float lat = asin(clamp(dir.y, -1.0, 1.0));
  float u = lon / (2.0 * 3.141592653589793) + 0.5;
  float v = 0.5 - (lat / 3.141592653589793);

  vec2 uv = vec2(u_tex_u0 + u * u_tex_uspan, u_tex_v0 + v * u_tex_vspan);
  vec4 base = texture2D(u_base, uv);

  if (u_use_win > 0.5) {
    float du = fracSigned01(u - u_win_uc);
    float halfspan = u_win_uspan * 0.5;
    if (abs(du) <= halfspan && v >= u_win_v0 && v <= (u_win_v0 + u_win_vspan)) {
      float wu = (du / max(1e-6, u_win_uspan)) + 0.5;
      float wv = (v - u_win_v0) / max(1e-6, u_win_vspan);
      vec4 hi = texture2D(u_win, vec2(wu, wv));
      gl_FragColor = mix(base, vec4(hi.rgb, 1.0), hi.a);
      return;
    }
  }

  gl_FragColor = base;
}
`;

const FS_CUBEMAP = `
precision highp float;
varying vec2 v_uv;
uniform sampler2D u_front;
uniform sampler2D u_back;
uniform sampler2D u_left;
uniform sampler2D u_right;
uniform sampler2D u_up;
uniform sampler2D u_down;
uniform float u_yaw;
uniform float u_pitch;
uniform float u_roll;
uniform float u_fov;
uniform vec2 u_res;

vec3 rot_yaw(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(c*v.x + s*v.z, v.y, -s*v.x + c*v.z);
}
vec3 rot_pitch(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(v.x, c*v.y - s*v.z, s*v.y + c*v.z);
}
vec3 rot_roll(vec3 v, float a) {
  float c = cos(a), s = sin(a);
  return vec3(c*v.x - s*v.y, s*v.x + c*v.y, v.z);
}

vec4 sample_face(int face, vec2 uv) {
  if (face == 0) return texture2D(u_front, uv);
  if (face == 1) return texture2D(u_back, uv);
  if (face == 2) return texture2D(u_left, uv);
  if (face == 3) return texture2D(u_right, uv);
  if (face == 4) return texture2D(u_up, uv);
  return texture2D(u_down, uv);
}

void main() {
  vec2 ndc = v_uv * 2.0 - 1.0;
  float aspect = u_res.x / max(1.0, u_res.y);
  float f = tan(u_fov * 0.5);
  // AuraStitch world convention: +Z forward, +X right, +Y up.
  vec3 dir = normalize(vec3(ndc.x * aspect * f, -ndc.y * f, 1.0));
  dir = rot_roll(dir, u_roll);
  dir = rot_pitch(dir, u_pitch);
  dir = rot_yaw(dir, u_yaw);

  vec3 a = abs(dir);
  int face = 0;
  vec2 uv = vec2(0.5);

  if (a.z >= a.x && a.z >= a.y) {
    if (dir.z > 0.0) {
      face = 0; // front +Z
      uv = vec2(dir.x / a.z, -dir.y / a.z);
    } else {
      face = 1; // back -Z
      uv = vec2(-dir.x / a.z, -dir.y / a.z);
    }
  } else if (a.x >= a.y && a.x >= a.z) {
    if (dir.x > 0.0) {
      face = 3; // right +X
      uv = vec2(-dir.z / a.x, -dir.y / a.x);
    } else {
      face = 2; // left -X
      uv = vec2(dir.z / a.x, -dir.y / a.x);
    }
  } else {
    if (dir.y > 0.0) {
      face = 4; // up +Y
      uv = vec2(dir.x / a.y, dir.z / a.y);
    } else {
      face = 5; // down -Y
      uv = vec2(dir.x / a.y, -dir.z / a.y);
    }
  }

  uv = (uv + 1.0) * 0.5;
  gl_FragColor = sample_face(face, uv);
}
`;

function setupQuad(gl, prog) {
  gl.useProgram(prog);
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(
    gl.ARRAY_BUFFER,
    new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]),
    gl.STATIC_DRAW
  );
  const loc = gl.getAttribLocation(prog, 'a_pos');
  gl.enableVertexAttribArray(loc);
  gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
  return {
    buf,
    uYaw: gl.getUniformLocation(prog, 'u_yaw'),
    uPitch: gl.getUniformLocation(prog, 'u_pitch'),
    uRoll: gl.getUniformLocation(prog, 'u_roll'),
    uFov: gl.getUniformLocation(prog, 'u_fov'),
    uRes: gl.getUniformLocation(prog, 'u_res'),
    uTexU0: gl.getUniformLocation(prog, 'u_tex_u0'),
    uTexUSpan: gl.getUniformLocation(prog, 'u_tex_uspan'),
    uTexV0: gl.getUniformLocation(prog, 'u_tex_v0'),
    uTexVSpan: gl.getUniformLocation(prog, 'u_tex_vspan'),
    // equirect-stream specific
    uUseWin: gl.getUniformLocation(prog, 'u_use_win'),
    uWinUc: gl.getUniformLocation(prog, 'u_win_uc'),
    uWinUSpan: gl.getUniformLocation(prog, 'u_win_uspan'),
    uWinV0: gl.getUniformLocation(prog, 'u_win_v0'),
    uWinVSpan: gl.getUniformLocation(prog, 'u_win_vspan'),
  };
}

function describeMeta(sceneCfg, yawRad, pitchRad, rollRad, fovRad, streamInfo) {
  const parts = [];
  const md = (sceneCfg && sceneCfg.metadata) || {};
  if (md.gps && typeof md.gps === 'object') {
    const lat = fmtOpt(md.gps.lat_deg, 6);
    const lon = fmtOpt(md.gps.lon_deg, 6);
    if (lat && lon) parts.push(`GPS ${lat}, ${lon}`);
  }
  if (typeof md.heading_deg === 'number' && Number.isFinite(md.heading_deg)) {
    parts.push(`Heading ${md.heading_deg.toFixed(1)} deg`);
  }
  parts.push(`Yaw ${radToDeg(yawRad).toFixed(1)} deg`);
  parts.push(`Pitch ${radToDeg(pitchRad).toFixed(1)} deg`);
  parts.push(`Roll ${radToDeg(rollRad).toFixed(1)} deg`);
  if (typeof md.roll_deg === 'number' && Number.isFinite(md.roll_deg)) {
    parts.push(`Meta roll ${md.roll_deg.toFixed(1)} deg`);
  }
  parts.push(`FOV ${radToDeg(fovRad).toFixed(1)} deg`);
  if (streamInfo) parts.push(streamInfo);
  return parts.join('  |  ');
}

function isLikelyMobile() {
  const small = Math.min(window.innerWidth || 0, window.innerHeight || 0) <= 900;
  const touch = (navigator.maxTouchPoints || 0) > 1;
  return small && touch;
}

const THEME_CSS_VARS_CACHE = new Map(); // cssUrl -> { vars: Map<string,string> }

function parseCssVarsFromText(text) {
  // Very small, best-effort parser for `--foo: value;` pairs.
  const out = new Map();
  if (typeof text !== 'string' || !text) return out;
  const re = /(--[A-Za-z0-9_-]+)\s*:\s*([^;\n\r]+)\s*;/g;
  let m = null;
  while ((m = re.exec(text))) {
    const k = m[1];
    const v = (m[2] || '').trim();
    if (!k || !v) continue;
    out.set(k, v);
  }
  return out;
}

async function loadThemeCssVars(cssUrl) {
  const key = String(cssUrl || '');
  if (!key) return new Map();
  if (THEME_CSS_VARS_CACHE.has(key)) return THEME_CSS_VARS_CACHE.get(key).vars;
  const res = await fetch(key, { cache: 'no-store' });
  if (!res.ok) throw new Error(`failed to load theme css: ${res.status}`);
  const txt = await res.text();
  const vars = parseCssVarsFromText(txt);
  THEME_CSS_VARS_CACHE.set(key, { vars });
  return vars;
}

function vec3(x, y, z) {
  return { x, y, z };
}

function normalize3(v) {
  const l = Math.sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
  if (l <= 0) return vec3(0, 0, 1);
  return vec3(v.x / l, v.y / l, v.z / l);
}

function rotYaw(v, a) {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return vec3(c * v.x + s * v.z, v.y, -s * v.x + c * v.z);
}

function rotPitch(v, a) {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return vec3(v.x, c * v.y - s * v.z, s * v.y + c * v.z);
}

function rotRoll(v, a) {
  const c = Math.cos(a);
  const s = Math.sin(a);
  return vec3(c * v.x - s * v.y, s * v.x + c * v.y, v.z);
}

function dirToUv(dir) {
  const lon = Math.atan2(dir.x, dir.z);
  const lat = Math.asin(clamp(dir.y, -1.0, 1.0));
  const u = lon / (2.0 * Math.PI) + 0.5;
  const v = 0.5 - lat / Math.PI;
  return { u, v };
}

function uvForNdc(ndcX, ndcY, yaw, pitch, roll, fov, resW, resH) {
  const aspect = resW / Math.max(1.0, resH);
  const f = Math.tan(fov * 0.5);
  let dir = normalize3(vec3(ndcX * aspect * f, -ndcY * f, 1.0));
  dir = rotRoll(dir, roll);
  dir = rotPitch(dir, pitch);
  dir = rotYaw(dir, yaw);
  return dirToUv(dir);
}

class TileCache {
  constructor(maxEntries) {
    this.maxEntries = Math.max(8, maxEntries | 0);
    this.map = new Map(); // key -> { img, t }
    this.t = 0;
  }

  get(key) {
    const e = this.map.get(key);
    if (!e) return null;
    e.t = ++this.t;
    return e.img;
  }

  set(key, img) {
    this.map.set(key, { img, t: ++this.t });
    this.evict();
  }

  evict() {
    while (this.map.size > this.maxEntries) {
      let oldestK = null;
      let oldestT = Infinity;
      for (const [k, v] of this.map.entries()) {
        if (v.t < oldestT) {
          oldestT = v.t;
          oldestK = k;
        }
      }
      if (oldestK === null) break;
      this.map.delete(oldestK);
    }
  }
}

class TileFetchQueue {
  constructor(maxConcurrent) {
    this.maxConcurrent = Math.max(1, maxConcurrent | 0);
    this.active = 0;
    this.queue = [];
    this.inflight = new Set();
  }

  enqueue(key, fn) {
    if (this.inflight.has(key)) return;
    this.inflight.add(key);
    this.queue.push({ key, fn });
    this.pump();
  }

  pump() {
    while (this.active < this.maxConcurrent && this.queue.length > 0) {
      const t = this.queue.shift();
      if (!t) break;
      this.active++;
      Promise.resolve()
        .then(() => t.fn())
        .catch(() => null)
        .finally(() => {
          this.active--;
          this.inflight.delete(t.key);
          this.pump();
        });
    }
  }
}

class DeepZoomStreamer {
  constructor(manifestUrl, manifest, opts) {
    this.manifestUrl = manifestUrl;
    this.manifest = manifest;
    this.tileSize = Math.max(1, manifest.tile_size | 0);
    this.format = String(manifest.format || 'jpg');
    this.levels = Array.isArray(manifest.levels) ? manifest.levels.slice() : [];
    this.levelByIndex = new Map();
    for (const lvl of this.levels) this.levelByIndex.set(lvl.level, lvl);

    const mobile = !!(opts && opts.mobile);
    const maxCache = mobile ? 96 : 256;
    const maxConc = mobile ? 4 : 10;
    this.maxConcurrent = maxConc;
    this.cache = new TileCache(maxCache);
    this.fetchQ = new TileFetchQueue(maxConc);

    this.baseLevel = 0;
    this.baseReady = false;
    this.baseCanvas = null;
    this.baseCanvasW = 1;
    this.baseCanvasH = 1;

    this.winCanvas = document.createElement('canvas');
    this.winCtx = this.winCanvas.getContext('2d', { alpha: true });
    this.winDirty = true;
    this.winTex = null;
    this.winParams = {
      use: 0,
      uc: 0,
      uspan: 1,
      v0: 0,
      vspan: 1,
    };

    this.stats = { wanted: 0, ready: 0, level: 0 };

    // Perf: avoid re-scanning / re-uploading every frame when nothing changes.
    this._frame = 0;
    this._lastWindowKey = '';
  }

  static async load(manifestUrl, opts) {
    const mf = await fetchJson(manifestUrl);
    if (!mf || mf.version !== 1 || mf.layout !== 'aurastitch-deepzoom-v1') {
      throw new Error('unsupported deep-zoom manifest');
    }
    return new DeepZoomStreamer(manifestUrl, mf, opts);
  }

  tileUrl(level, x, y) {
    const base = new URL('.', this.manifestUrl);
    const rel = String(this.manifest.path_template || '')
      .replace('{level}', String(level))
      .replace('{x}', String(x))
      .replace('{y}', String(y));
    return new URL(rel, base).toString();
  }

  chooseBaseLevel(maxWidth) {
    let best = 0;
    for (const lvl of this.levels) {
      if (lvl.width <= maxWidth && lvl.height <= Math.floor(maxWidth / 2)) {
        if (lvl.level > best) best = lvl.level;
      }
    }
    this.baseLevel = best;
  }

  async buildBaseTexture(gl, unit, maxWidth) {
    this.chooseBaseLevel(maxWidth);
    const lvl = this.levelByIndex.get(this.baseLevel);
    if (!lvl) throw new Error('deep-zoom missing base level');

    const canvas = document.createElement('canvas');
    canvas.width = Math.max(1, lvl.width | 0);
    canvas.height = Math.max(1, lvl.height | 0);
    const ctx = canvas.getContext('2d', { alpha: false });
    if (!ctx) throw new Error('canvas not available');

    const tilesX = Math.max(1, lvl.tiles_x | 0);
    const tilesY = Math.max(1, lvl.tiles_y | 0);

    const tasks = [];
    for (let ty = 0; ty < tilesY; ty++) {
      for (let tx = 0; tx < tilesX; tx++) tasks.push({ tx, ty });
    }
    await promisePool(tasks, this.maxConcurrent, async (t) => {
      const tx = t.tx;
      const ty = t.ty;
      const key = `L${this.baseLevel}:${tx},${ty}`;
      const url = this.tileUrl(this.baseLevel, tx, ty);
      const img = await loadImage(url);
      this.cache.set(key, img);
      const x0 = tx * this.tileSize;
      const y0 = ty * this.tileSize;
      ctx.drawImage(img, x0, y0);
      return null;
    });

    this.baseCanvas = canvas;
    this.baseCanvasW = canvas.width;
    this.baseCanvasH = canvas.height;
    this.baseReady = true;

    // Upload as RGB (opaque base).
    const tex = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, canvas);
    return tex;
  }

  destroy(gl) {
    if (!gl) return;
    if (this.winTex) {
      try { gl.deleteTexture(this.winTex); } catch (_e) {}
    }
    this.winTex = null;
  }

  chooseStreamLevel(neededWidth, maxLevelCap) {
    let level = 0;
    for (const lvl of this.levels) {
      if (lvl.level > maxLevelCap) continue;
      if (lvl.width >= neededWidth) {
        level = lvl.level;
        break;
      }
      level = lvl.level;
    }
    return level;
  }

  updateWindow(gl, unit, yaw, pitch, roll, fov, resW, resH, mobile) {
    this._frame = (this._frame + 1) | 0;
    if (!this.baseReady) {
      this.winParams.use = 0;
      return;
    }

    const neededWidth = (resW * (2.0 * Math.PI)) / Math.max(1e-3, fov);

    // Mobile fallback: cap maximum streamed resolution.
    const devMem = typeof navigator.deviceMemory === 'number' ? navigator.deviceMemory : null;
    const maxLevel = Math.max(...this.levels.map((l) => l.level | 0));
    let maxCap = maxLevel;
    if (mobile) maxCap = Math.max(0, maxLevel - 1);
    if (devMem !== null && devMem <= 4) maxCap = Math.max(0, maxLevel - 2);

    const level = this.chooseStreamLevel(neededWidth, maxCap);
    const lvl = this.levelByIndex.get(level);
    if (!lvl) {
      this.winParams.use = 0;
      return;
    }

    // Compute view bounds in UV around the current yaw.
    const corners = [
      uvForNdc(-1, -1, yaw, pitch, roll, fov, resW, resH),
      uvForNdc(1, -1, yaw, pitch, roll, fov, resW, resH),
      uvForNdc(-1, 1, yaw, pitch, roll, fov, resW, resH),
      uvForNdc(1, 1, yaw, pitch, roll, fov, resW, resH),
    ];

    const uc = wrap01(yaw / (2.0 * Math.PI) + 0.5);
    let halfU = 0.01;
    let vMin = 1.0;
    let vMax = 0.0;
    for (const c of corners) {
      const du = Math.abs(fracSigned01(c.u - uc));
      halfU = Math.max(halfU, du);
      vMin = Math.min(vMin, c.v);
      vMax = Math.max(vMax, c.v);
    }
    let uspan = clamp(halfU * 2.2, 0.08, 0.75);
    let vspan = clamp((vMax - vMin) * 2.2, 0.10, 0.75);

    // Clamp vertical span into [0,1].
    vspan = Math.min(vspan, 1.0);
    const vCenter = clamp((vMin + vMax) * 0.5, 0.0, 1.0);
    let v0 = clamp(vCenter - vspan * 0.5, 0.0, 1.0 - vspan);

    // Convert spans to pixel window in the selected level.
    const lw = Math.max(1, lvl.width | 0);
    const lh = Math.max(1, lvl.height | 0);
    const tileSize = this.tileSize;
    const winPW = Math.max(1, Math.ceil(uspan * lw));
    const winPH = Math.max(1, Math.ceil(vspan * lh));

    // Output canvas size cap.
    const maxTex = mobile ? 1024 : 2048;
    const s = Math.min(1.0, maxTex / winPW, maxTex / winPH);
    const outW = Math.max(1, Math.floor(winPW * s));
    const outH = Math.max(1, Math.floor(winPH * s));

    const ucPx = Math.round(uc * lw);
    const startX = ucPx - Math.floor(winPW / 2);
    const startY = Math.floor(v0 * lh);
    const endX = startX + winPW;
    const endY = startY + winPH;

    // Use aligned window params that match the integer pixel window we actually sampled.
    const ucAligned = wrap01(ucPx / lw);
    const uspanAligned = clamp(winPW / lw, 1.0 / lw, 1.0);
    const v0Aligned = clamp(startY / lh, 0.0, 1.0);
    const vspanAligned = clamp(winPH / lh, 1.0 / lh, 1.0);

    const windowKey = `${level}:${ucPx}:${startY}:${winPW}:${winPH}:${outW}:${outH}`;
    const windowChanged = windowKey !== this._lastWindowKey;
    if (windowChanged) {
      this.winDirty = true;
      this._lastWindowKey = windowKey;
    }

    // If nothing is dirty and the window hasn't changed, only rescan occasionally to allow retries
    // after network failures.
    if (!this.winDirty && !windowChanged && this.winTex && (this._frame % 12) !== 0) {
      this.winParams.use = 1;
      this.winParams.uc = ucAligned;
      this.winParams.uspan = uspanAligned;
      this.winParams.v0 = v0Aligned;
      this.winParams.vspan = vspanAligned;
      return this.winTex;
    }

    // (Re)allocate and redraw the window canvas only when needed.
    this.winCanvas.width = outW;
    this.winCanvas.height = outH;
    const ctx = this.winCtx;
    if (!ctx) {
      this.winParams.use = 0;
      return;
    }
    ctx.clearRect(0, 0, outW, outH);

    // Compute needed tiles (wrapping horizontally).
    const tilesX = Math.max(1, lvl.tiles_x | 0);
    const tilesY = Math.max(1, lvl.tiles_y | 0);
    const tx0 = Math.floor(startX / tileSize);
    const tx1 = Math.floor((endX - 1) / tileSize);
    const ty0 = Math.floor(startY / tileSize);
    const ty1 = Math.floor((endY - 1) / tileSize);

    let wanted = 0;
    let ready = 0;

    for (let ty = ty0; ty <= ty1; ty++) {
      if (ty < 0 || ty >= tilesY) continue;
      for (let tx = tx0; tx <= tx1; tx++) {
        const txm = ((tx % tilesX) + tilesX) % tilesX;
        const key = `L${level}:${txm},${ty}`;
        wanted++;
        const cached = this.cache.get(key);
        if (!cached) {
          const url = this.tileUrl(level, txm, ty);
          this.fetchQ.enqueue(key, async () => {
            const img = await loadImage(url);
            this.cache.set(key, img);
            this.winDirty = true;
          });
          continue;
        }
        ready++;

        const tileX0 = tx * tileSize;
        const tileY0 = ty * tileSize;
        const srcW = cached.width || tileSize;
        const srcH = cached.height || tileSize;

        // Map unwrapped tile position into window canvas.
        const dx0 = (tileX0 - startX) * s;
        const dy0 = (tileY0 - startY) * s;
        ctx.drawImage(cached, dx0, dy0, srcW * s, srcH * s);
      }
    }

    // Upload / update window texture (reused to avoid leaks).
    if (!this.winTex) {
      this.winTex = gl.createTexture();
      gl.activeTexture(gl.TEXTURE0 + unit);
      gl.bindTexture(gl.TEXTURE_2D, this.winTex);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    }
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, this.winTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, this.winCanvas);

    this.winParams.use = 1;
    this.winParams.uc = ucAligned;
    this.winParams.uspan = uspanAligned;
    this.winParams.v0 = v0Aligned;
    this.winParams.vspan = vspanAligned;

    this.stats = { wanted, ready, level };
    this.winDirty = false;
    return this.winTex;
  }
}

function normalizeSceneConfig(cfg) {
  if (!cfg || typeof cfg !== 'object') return null;

  if (cfg.version === 1) {
    return {
      version: 1,
      mode: String(cfg.mode || 'equirect').toLowerCase(),
      width: cfg.width | 0,
      height: cfg.height | 0,
      cubemap_face_size: cfg.cubemap_face_size | 0,
      deep_zoom_manifest: cfg.deep_zoom_manifest || null,
      assets: cfg.assets || {},
      stereo: normalizeStereoConfig(cfg.stereo),
      metadata: cfg.metadata || {},
      scene: {
        id: 'scene',
        title: null,
        initial_view: null,
      },
      theme: cfg.theme || null,
    };
  }

  if (cfg.version === 2) {
    const sc = (cfg.scene && typeof cfg.scene === 'object') ? cfg.scene : {};
    return {
      version: 2,
      mode: String(cfg.mode || 'equirect').toLowerCase(),
      width: cfg.width | 0,
      height: cfg.height | 0,
      cubemap_face_size: cfg.cubemap_face_size | 0,
      deep_zoom_manifest: cfg.deep_zoom_manifest || null,
      assets: cfg.assets || {},
      stereo: normalizeStereoConfig(cfg.stereo),
      metadata: cfg.metadata || {},
      scene: {
        id: String(sc.id || 'scene'),
        title: typeof sc.title === 'string' ? sc.title : null,
        initial_view: sc.initial_view || null,
      },
      theme: cfg.theme || null,
    };
  }

  return null;
}

function normalizeStereoConfig(st) {
  if (!st || typeof st !== 'object') return null;
  const enabled = !!st.enabled;
  if (!enabled) return null;

  let layout = String(st.layout || 'separate').toLowerCase();
  if (layout === 'side-by-side' || layout === 'side_by_side' || layout === 'sidebyside') layout = 'sbs';
  if (layout === 'over-under' || layout === 'over_under' || layout === 'overunder' || layout === 'tb') layout = 'ou';
  if (layout !== 'separate' && layout !== 'sbs' && layout !== 'ou') layout = 'separate';

  const out = {
    enabled: true,
    layout,
    left: (typeof st.left === 'string' && st.left.trim()) ? st.left.trim() : null,
    right: (typeof st.right === 'string' && st.right.trim()) ? st.right.trim() : null,
    combined: (typeof st.combined === 'string' && st.combined.trim()) ? st.combined.trim() : null,
  };

  if (layout === 'separate') {
    if (!out.left || !out.right) return null;
  } else {
    // For combined layouts, prefer `combined`; fall back to left/right if present.
    if (!out.combined && !(out.left && out.right)) return null;
  }

  return out;
}

function selectStereoSourceMode(st, hasCombined, hasSeparate) {
  if (!st || !st.enabled) return 'mono';
  if (st.layout === 'separate') return hasSeparate ? 'separate' : 'mono';
  if (hasCombined) return 'combined';
  if (hasSeparate) return 'separate';
  return 'mono';
}

function xmlUnescapeAttr(s) {
  return String(s || '')
    .replace(/&quot;/g, '"')
    .replace(/&apos;/g, "'")
    .replace(/&gt;/g, '>')
    .replace(/&lt;/g, '<')
    .replace(/&amp;/g, '&');
}

function parseNumberAttr(v) {
  if (v == null) return null;
  const n = Number(xmlUnescapeAttr(v));
  return Number.isFinite(n) ? n : null;
}

function parseBoolAttr(v) {
  if (v == null) return null;
  const s = xmlUnescapeAttr(v).toLowerCase();
  if (s === 'true' || s === '1') return true;
  if (s === 'false' || s === '0') return false;
  return null;
}

function extractDescriptionAttrs(packet) {
  if (typeof packet !== 'string') return {};
  const m = packet.match(/<rdf:Description\b([^>]*)\/?>/i);
  if (!m) return {};
  const attrs = {};
  const re = /([A-Za-z0-9_:.\-]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
  let mm;
  while ((mm = re.exec(m[1])) !== null) {
    attrs[mm[1]] = mm[2] != null ? mm[2] : mm[3] || '';
  }
  return attrs;
}

function parseEmbeddedMetadataFromXmp(packet) {
  const attrs = extractDescriptionAttrs(packet);
  const gpsLat = parseNumberAttr(attrs['exif:GPSLatitude']);
  const gpsLon = parseNumberAttr(attrs['exif:GPSLongitude']);
  const gpsAlt = parseNumberAttr(attrs['exif:GPSAltitude']);
  return {
    metadata: {
      gps: gpsLat != null && gpsLon != null ? { lat_deg: gpsLat, lon_deg: gpsLon, alt_m: gpsAlt } : null,
      heading_deg: parseNumberAttr(attrs['GPano:PoseHeadingDegrees']) ?? parseNumberAttr(attrs['exif:GPSImgDirection']),
      pitch_deg: parseNumberAttr(attrs['GPano:PosePitchDegrees']),
      roll_deg: parseNumberAttr(attrs['GPano:PoseRollDegrees']),
    },
    gpano: {
      projection_type: attrs['GPano:ProjectionType'] ? xmlUnescapeAttr(attrs['GPano:ProjectionType']) : null,
      use_panorama_viewer: parseBoolAttr(attrs['GPano:UsePanoramaViewer']),
      full_width_pixels: parseNumberAttr(attrs['GPano:FullPanoWidthPixels']),
      full_height_pixels: parseNumberAttr(attrs['GPano:FullPanoHeightPixels']),
      cropped_area_image_width_pixels: parseNumberAttr(attrs['GPano:CroppedAreaImageWidthPixels']),
      cropped_area_image_height_pixels: parseNumberAttr(attrs['GPano:CroppedAreaImageHeightPixels']),
      cropped_area_left_pixels: parseNumberAttr(attrs['GPano:CroppedAreaLeftPixels']),
      cropped_area_top_pixels: parseNumberAttr(attrs['GPano:CroppedAreaTopPixels']),
      stitching_software: attrs['GPano:StitchingSoftware'] ? xmlUnescapeAttr(attrs['GPano:StitchingSoftware']) : null,
    },
  };
}

const XMP_ID = new Uint8Array([104, 116, 116, 112, 58, 47, 47, 110, 115, 46, 97, 100, 111, 98, 101, 46, 99, 111, 109, 47, 120, 97, 112, 47, 49, 46, 48, 47, 0]);
const TEXT_DECODER = typeof TextDecoder !== 'undefined' ? new TextDecoder('utf-8') : null;

function asBytes(input) {
  if (input instanceof Uint8Array) return input;
  if (input instanceof ArrayBuffer) return new Uint8Array(input);
  if (ArrayBuffer.isView(input)) return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  return new Uint8Array(0);
}

function startsWithBytes(bytes, prefix) {
  if (!bytes || bytes.length < prefix.length) return false;
  for (let i = 0; i < prefix.length; i++) {
    if (bytes[i] !== prefix[i]) return false;
  }
  return true;
}

function decodeUtf8(bytes) {
  if (!TEXT_DECODER) return null;
  try {
    return TEXT_DECODER.decode(bytes);
  } catch (_e) {
    return null;
  }
}

function jpegExtractFirstXmpPacket(input) {
  const bytes = asBytes(input);
  if (bytes.length < 2 || bytes[0] !== 0xff || bytes[1] !== 0xd8) return null;
  let i = 2;
  while (i + 4 <= bytes.length) {
    if (bytes[i] !== 0xff) break;
    const marker = bytes[i + 1];
    if (marker === 0xda || marker === 0xd9) break;
    if ((marker >= 0xd0 && marker <= 0xd7) || marker === 0x01) {
      i += 2;
      continue;
    }
    const len = (bytes[i + 2] << 8) | bytes[i + 3];
    if (len < 2 || i + 2 + len > bytes.length) break;
    if (marker === 0xe1) {
      const payload = bytes.subarray(i + 4, i + 2 + len);
      if (startsWithBytes(payload, XMP_ID)) {
        return decodeUtf8(payload.subarray(XMP_ID.length));
      }
    }
    i += 2 + len;
  }
  return null;
}

function tiffTypeSize(typeId) {
  switch (typeId) {
    case 1:
    case 2:
    case 6:
    case 7:
      return 1;
    case 3:
    case 8:
      return 2;
    case 4:
    case 9:
    case 11:
      return 4;
    case 5:
    case 10:
    case 12:
    case 16:
    case 17:
    case 18:
      return 8;
    default:
      return null;
  }
}

function readTiffHeader(bytes) {
  if (bytes.length < 8) return null;
  const sig = String.fromCharCode(bytes[0], bytes[1]);
  const little = sig === 'II' ? true : sig === 'MM' ? false : null;
  if (little == null) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const magic = view.getUint16(2, little);
  if (magic === 42) {
    return { little, big: false, firstIfdOffset: view.getUint32(4, little) };
  }
  if (magic === 43 && typeof view.getBigUint64 === 'function') {
    const offsetSize = view.getUint16(4, little);
    const zero = view.getUint16(6, little);
    if (offsetSize !== 8 || zero !== 0) return null;
    return { little, big: true, firstIfdOffset: Number(view.getBigUint64(8, little)) };
  }
  return null;
}

function tiffExtractFirstXmpPacket(input) {
  const bytes = asBytes(input);
  const header = readTiffHeader(bytes);
  if (!header) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const ifdOffset = header.firstIfdOffset;
  if (!Number.isFinite(ifdOffset) || ifdOffset <= 0 || ifdOffset >= bytes.length) return null;
  const entryCount = header.big
    ? Number(view.getBigUint64(ifdOffset, header.little))
    : view.getUint16(ifdOffset, header.little);
  const entrySize = header.big ? 20 : 12;
  const valueFieldOffsetDelta = header.big ? 12 : 8;
  const countOffsetDelta = 4;
  let cur = ifdOffset + (header.big ? 8 : 2);
  for (let idx = 0; idx < entryCount; idx++) {
    if (cur + entrySize > bytes.length) return null;
    const tag = view.getUint16(cur, header.little);
    const typeId = view.getUint16(cur + 2, header.little);
    const count = header.big
      ? Number(view.getBigUint64(cur + countOffsetDelta, header.little))
      : view.getUint32(cur + countOffsetDelta, header.little);
    if (tag === 700) {
      const typeSize = tiffTypeSize(typeId);
      if (!typeSize) return null;
      const len = count * typeSize;
      const inlineLimit = header.big ? 8 : 4;
      let raw;
      if (len <= inlineLimit) {
        raw = bytes.subarray(cur + valueFieldOffsetDelta, cur + valueFieldOffsetDelta + len);
      } else {
        const valueOffset = header.big
          ? Number(view.getBigUint64(cur + valueFieldOffsetDelta, header.little))
          : view.getUint32(cur + valueFieldOffsetDelta, header.little);
        if (!Number.isFinite(valueOffset) || valueOffset < 0 || valueOffset + len > bytes.length) return null;
        raw = bytes.subarray(valueOffset, valueOffset + len);
      }
      return decodeUtf8(raw);
    }
    cur += entrySize;
  }
  return null;
}

function extractEmbeddedMetadataFromBytes(input) {
  const bytes = asBytes(input);
  if (!bytes.length) return null;
  const packet =
    (bytes[0] === 0xff && bytes[1] === 0xd8)
      ? jpegExtractFirstXmpPacket(bytes)
      : ((bytes[0] === 0x49 && bytes[1] === 0x49) || (bytes[0] === 0x4d && bytes[1] === 0x4d))
        ? tiffExtractFirstXmpPacket(bytes)
        : null;
  return packet ? parseEmbeddedMetadataFromXmp(packet) : null;
}

async function hydrateMetadataFromEmbeddedAsset(cfg, cfgUrl) {
  if (!cfg || cfg.mode !== 'equirect') return cfg;
  const meta = cfg.metadata || {};
  const hasSupportedMetadata =
    typeof meta.heading_deg === 'number' ||
    typeof meta.pitch_deg === 'number' ||
    typeof meta.roll_deg === 'number' ||
    (meta.gps && typeof meta.gps === 'object');
  if (hasSupportedMetadata) return cfg;
  const eqPath = cfg.assets && cfg.assets.equirect ? String(cfg.assets.equirect) : null;
  if (!eqPath || typeof fetch !== 'function') return cfg;
  try {
    const baseUrl = new URL('.', new URL(cfgUrl, window.location.href));
    const assetUrl = new URL(eqPath, baseUrl).toString();
    const resp = await fetch(assetUrl);
    if (!resp.ok) return cfg;
    const embedded = extractEmbeddedMetadataFromBytes(await resp.arrayBuffer());
    if (!embedded || !embedded.metadata) return cfg;
    return {
      ...cfg,
      metadata: {
        ...embedded.metadata,
        ...meta,
      },
    };
  } catch (_e) {
    return cfg;
  }
}

function normalizeTourConfig(tour) {
  if (!tour || typeof tour !== 'object') return null;
  if (tour.version !== 1) return null;
  const scenes = Array.isArray(tour.scenes) ? tour.scenes : [];
  return {
    version: 1,
    title: typeof tour.title === 'string' ? tour.title : null,
    initial_scene: typeof tour.initial_scene === 'string' ? tour.initial_scene : null,
    theme: tour.theme || null,
    scenes: scenes
      .filter((s) => s && typeof s === 'object')
      .map((s) => ({
        id: String(s.id || ''),
        title: typeof s.title === 'string' ? s.title : null,
        config: String(s.config || ''),
        initial_view: s.initial_view || null,
        hotspots: Array.isArray(s.hotspots) ? s.hotspots : [],
      }))
      .filter((s) => s.id && s.config),
  };
}

function resolveInitialView(tourEntry, cfg, fallback = null) {
  const metadataView =
    cfg && cfg.metadata && (
      typeof cfg.metadata.heading_deg === 'number' ||
      typeof cfg.metadata.pitch_deg === 'number' ||
      typeof cfg.metadata.roll_deg === 'number'
    )
      ? {
          yaw_deg: typeof cfg.metadata.heading_deg === 'number' ? cfg.metadata.heading_deg : 0,
          pitch_deg: typeof cfg.metadata.pitch_deg === 'number' ? cfg.metadata.pitch_deg : 0,
          roll_deg: typeof cfg.metadata.roll_deg === 'number' ? cfg.metadata.roll_deg : 0,
          fov_deg: 75,
        }
      : null;
  return (
    (tourEntry && tourEntry.initial_view) ||
    (cfg && cfg.scene && cfg.scene.initial_view) ||
    metadataView ||
    fallback
  );
}

function makeDefaultDom(container) {
  container.innerHTML = `
    <div data-as-root>
      <canvas data-as="gl" aria-label="Panorama viewer"></canvas>
      <div data-as="hotspots" aria-hidden="true"></div>
      <div data-as="hud">
        <div class="hud-top">
          <div class="brand" data-as="scene-title">AuraStitch Viewer</div>
          <div class="meta" data-as="meta"></div>
        </div>
        <div class="hud-bottom">
          <button data-as="btn-reset" type="button">Reset</button>
          <button data-as="btn-stereo" type="button" hidden>Stereo</button>
          <button data-as="btn-fullscreen" type="button">Fullscreen</button>
        </div>
      </div>
    </div>
  `;
  return qs(container, '[data-as-root]');
}

function buildHotspotElements(container, hotspots) {
  container.innerHTML = '';
  const els = [];
  for (const hs of hotspots) {
    if (!hs || typeof hs !== 'object') continue;
    const id = String(hs.id || '');
    const title = typeof hs.title === 'string' ? hs.title : '';
    const el = document.createElement('button');
    el.type = 'button';
    el.className = 'hotspot';
    el.dataset.hotspotId = id;
    el.setAttribute('aria-label', title || 'Hotspot');
    container.appendChild(el);
    els.push({ el, hs });
  }
  return els;
}

function hotspotToScreen(hsYawDeg, hsPitchDeg, yaw, pitch, roll, fov, w, h) {
  // Convert hotspot direction (world) to camera space.
  const hy = degToRad(hsYawDeg);
  const hp = degToRad(hsPitchDeg);
  let dir = vec3(Math.sin(hy) * Math.cos(hp), Math.sin(hp), Math.cos(hy) * Math.cos(hp));

  // Apply inverse camera rotation.
  dir = rotYaw(dir, -yaw);
  dir = rotPitch(dir, -pitch);
  dir = rotRoll(dir, -roll);

  if (dir.z <= 1e-3) return null;
  const aspect = w / Math.max(1.0, h);
  const t = Math.tan(fov * 0.5);
  const nx = (dir.x / dir.z) / (aspect * t);
  const ny = (-dir.y / dir.z) / t;
  if (!Number.isFinite(nx) || !Number.isFinite(ny)) return null;
  if (Math.abs(nx) > 1.2 || Math.abs(ny) > 1.2) return null;
  const sx = (nx * 0.5 + 0.5) * w;
  const sy = (ny * 0.5 + 0.5) * h;
  return { x: sx, y: sy };
}

class Viewer {
  constructor(opts) {
    this.opts = opts || {};
    const defaultMount =
      this.opts.container ||
      document.querySelector('[data-as-root]') ||
      document.getElementById('app') ||
      document.body;
    this.container = defaultMount;

    // For embedded use, make the mount a positioning context.
    if (this.opts.container && this.container && this.container !== document.body) {
      try {
        const cs = window.getComputedStyle(this.container);
        if (cs && cs.position === 'static') {
          this.container.style.position = 'relative';
        }
      } catch (_e) {
        // ignore
      }
    }

    // Root is either the mount itself (standalone), or a child created for embeds.
    this.root =
      (this.container && this.container.matches && this.container.matches('[data-as-root]'))
        ? this.container
        : qs(this.container, '[data-as-root], #app') || this.container;

    // Ensure the DOM exists inside the selected root.
    const existingCanvas = qs(this.root, 'canvas[data-as="gl"], canvas#gl');
    if (!existingCanvas) {
      const created = makeDefaultDom(this.container);
      this.root = created || this.container;
    }

    this.canvas = qs(this.root, 'canvas[data-as="gl"], canvas#gl');
    this.hotspotsEl = qs(this.root, '[data-as="hotspots"], #hotspots');
    this.metaEl = qs(this.root, '[data-as="meta"], #meta');
    this.sceneTitleEl = qs(this.root, '[data-as="scene-title"], #scene-title');
    this.btnReset = qs(this.root, '[data-as="btn-reset"], #btn-reset');
    this.btnStereo = qs(this.root, '[data-as="btn-stereo"], #btn-stereo');
    this.btnFs = qs(this.root, '[data-as="btn-fullscreen"], #btn-fullscreen');

    this.mobile = isLikelyMobile();
    this.tour = null;
    this.sceneIndex = new Map(); // id -> tour scene
    this.curSceneId = null;
    this.curSceneCfg = null;
    this.curSceneCfgUrl = null;
    this.bundleBaseUrl = null;
    this.hotspotEls = [];

    this.gl = null;
    this.prog = null;
    this.uni = null;
    this._quadBuf = null;

    this.mode = 'equirect';
    this.yaw = 0.0;
    this.pitch = 0.0;
    this.roll = 0.0;
    this.fov = degToRad(75.0);

    this.baseTex = null;
    this.winTex = null;
    this.streamer = null;

    this.stereo = null;
    this.stereoMode = 'mono'; // 'mono'|'stereo'
    this.stereoTexL = null;
    this.stereoTexR = null;
    this.stereoCombinedTex = null;

    this.cubemap = null;
    this.cubemapTex = null;

    this.dragging = false;
    this.lastX = 0;
    this.lastY = 0;
    this.lastTouchDist = null;

    this._raf = 0;
    this._appliedThemeKeys = new Set();
    this._cleanupFns = [];
  }

  async init() {
    if (!this.canvas) throw new Error('canvas not found');
    const gl = this.canvas.getContext('webgl', {
      antialias: true,
      alpha: false,
      premultipliedAlpha: false,
      preserveDrawingBuffer: false,
    });
    if (!gl) throw new Error('WebGL not available');
    this.gl = gl;

    this.setupInteraction();
    await this.loadInitialConfig();
    this.startLoop();
    return this;
  }

  async loadInitialConfig() {
    if (this.opts.tourConfig) {
      const tourUrl = this.opts.tourConfigUrl || window.location.href;
      await this.loadInlineTourConfig(this.opts.tourConfig, tourUrl);
      return;
    }

    if (this.opts.sceneConfig) {
      const cfgUrl = this.opts.sceneConfigUrl || window.location.href;
      await this.loadSingleSceneConfig(this.opts.sceneConfig, cfgUrl);
      return;
    }

    const tourPath = this.opts.tourPath || DEFAULT_TOUR_PATH;
    const configPath = this.opts.configPath || DEFAULT_CONFIG_PATH;
    const tourUrl = new URL(String(tourPath), window.location.href).toString();
    const configUrl = new URL(String(configPath), window.location.href).toString();

    const tourRaw = await fetchJsonMaybe(tourUrl);
    const tour = normalizeTourConfig(tourRaw);
    if (tour) {
      this.tour = tour;
      this.bundleBaseUrl = new URL('.', tourUrl).toString();
      this.sceneIndex.clear();
      for (const s of tour.scenes) this.sceneIndex.set(s.id, s);
      const initId = tour.initial_scene || (tour.scenes[0] ? tour.scenes[0].id : null);
      if (!initId) throw new Error('tour has no scenes');
      await this.applyThemeLayers([tour.theme]);
      await this.loadScene(initId);
      return;
    }

    const cfgRaw = await fetchJson(configUrl);
    this.bundleBaseUrl = new URL('.', configUrl).toString();
    await this.loadSingleSceneConfig(cfgRaw, configUrl);
  }

  async loadInlineTourConfig(tourRaw, tourUrl) {
    const tour = normalizeTourConfig(tourRaw);
    if (!tour) throw new Error('unsupported tour config');
    this.tour = tour;
    this.bundleBaseUrl = new URL('.', new URL(String(tourUrl), window.location.href)).toString();
    this.sceneIndex.clear();
    for (const s of tour.scenes) this.sceneIndex.set(s.id, s);
    const initId = tour.initial_scene || (tour.scenes[0] ? tour.scenes[0].id : null);
    if (!initId) throw new Error('tour has no scenes');
    await this.applyThemeLayers([tour.theme]);
    await this.loadScene(initId);
  }

  async loadSingleSceneConfig(cfgRaw, cfgPath) {
    const cfg = normalizeSceneConfig(cfgRaw);
    if (!cfg) throw new Error('unsupported config');
    await this.applyThemeLayers([cfg.theme]);
    this.tour = null;
    await this.loadSceneFromConfig(cfg, cfgPath, null);
  }

  async loadScene(sceneId) {
    if (!this.tour) throw new Error('not in tour mode');
    const entry = this.sceneIndex.get(sceneId);
    if (!entry) throw new Error(`unknown scene: ${sceneId}`);
    if (!this.bundleBaseUrl) throw new Error('missing tour base url');
    const cfgUrl = new URL(String(entry.config), this.bundleBaseUrl).toString();
    const cfgRaw = await fetchJson(cfgUrl);
    const cfg = normalizeSceneConfig(cfgRaw);
    if (!cfg) throw new Error('unsupported scene config');
    await this.applyThemeLayers([this.tour.theme, cfg.theme]);
    await this.loadSceneFromConfig(cfg, cfgUrl, entry);
  }

  setViewDeg(v) {
    if (!v || typeof v !== 'object') return;
    if (typeof v.yaw_deg === 'number' && Number.isFinite(v.yaw_deg)) {
      this.yaw = wrapPi(degToRad(v.yaw_deg));
    }
    if (typeof v.pitch_deg === 'number' && Number.isFinite(v.pitch_deg)) {
      this.pitch = clamp(degToRad(v.pitch_deg), degToRad(-85), degToRad(85));
    }
    if (typeof v.roll_deg === 'number' && Number.isFinite(v.roll_deg)) {
      this.roll = wrapPi(degToRad(v.roll_deg));
    }
    if (typeof v.fov_deg === 'number' && Number.isFinite(v.fov_deg)) {
      this.fov = clamp(degToRad(v.fov_deg), degToRad(25), degToRad(110));
    }
  }

  getViewDeg() {
    return {
      yaw_deg: radToDeg(this.yaw),
      pitch_deg: radToDeg(this.pitch),
      roll_deg: radToDeg(this.roll),
      fov_deg: radToDeg(this.fov),
    };
  }

  async applyThemeLayers(themes) {
    const scope = this.root || document.documentElement;
    const base = this.bundleBaseUrl || new URL('.', window.location.href).toString();
    const desired = new Map();

    const list = Array.isArray(themes) ? themes : [];
    for (const theme of list) {
      if (!theme || typeof theme !== 'object') continue;

      // Optional CSS file (best-effort): parse CSS variables and apply them.
      if (typeof theme.css_path === 'string') {
        const p = theme.css_path.trim();
        if (p) {
          try {
            const cssUrl = new URL(p, base).toString();
            const vars = await loadThemeCssVars(cssUrl);
            for (const [k, v] of vars.entries()) {
              if (!k.startsWith('--')) continue;
              desired.set(k, v);
            }
          } catch (_e) {
            // ignore theme css load failures
          }
        }
      }

      // Inline vars from JSON override CSS vars.
      const varsObj = theme.vars;
      if (varsObj && typeof varsObj === 'object') {
        for (const k of Object.keys(varsObj)) {
          const v = varsObj[k];
          if (typeof v !== 'string') continue;
          if (!k.startsWith('--')) continue;
          desired.set(k, v);
        }
      }
    }

    // Remove keys that were previously applied but are no longer present.
    for (const k of this._appliedThemeKeys) {
      if (!desired.has(k)) scope.style.removeProperty(k);
    }

    for (const [k, v] of desired.entries()) {
      scope.style.setProperty(k, v);
    }
    this._appliedThemeKeys = new Set(desired.keys());
  }

  async enterFullscreen() {
    await requestFullscreen(this.root || document.documentElement);
  }

  async exitFullscreen() {
    await exitFullscreen();
  }

  async toggleFullscreen() {
    if (isFullscreen()) await this.exitFullscreen();
    else await this.enterFullscreen();
  }

  cleanupGlResources() {
    const gl = this.gl;
    if (!gl) return;

    const streamer = this.streamer;
    if (streamer && typeof streamer.destroy === 'function') {
      try {
        streamer.destroy(gl);
        // Streamer owns the window texture; avoid double-delete.
        this.winTex = null;
      } catch (_e) {
        // ignore
      }
    }
    this.streamer = null;

    if (this.winTex) {
      try { gl.deleteTexture(this.winTex); } catch (_e) {}
      this.winTex = null;
    }
    if (this.baseTex) {
      try { gl.deleteTexture(this.baseTex); } catch (_e) {}
      this.baseTex = null;
    }

    if (this.stereoTexL) {
      try { gl.deleteTexture(this.stereoTexL); } catch (_e) {}
      this.stereoTexL = null;
    }
    if (this.stereoTexR) {
      try { gl.deleteTexture(this.stereoTexR); } catch (_e) {}
      this.stereoTexR = null;
    }
    if (this.stereoCombinedTex) {
      try { gl.deleteTexture(this.stereoCombinedTex); } catch (_e) {}
      this.stereoCombinedTex = null;
    }
    this.stereo = null;
    this.stereoMode = 'mono';

    if (this.cubemapTex && typeof this.cubemapTex === 'object') {
      for (const k of Object.keys(this.cubemapTex)) {
        const t = this.cubemapTex[k];
        if (t) {
          try { gl.deleteTexture(t); } catch (_e) {}
        }
      }
    }
    this.cubemapTex = null;
    this.cubemap = null;

    if (this._quadBuf) {
      try { gl.deleteBuffer(this._quadBuf); } catch (_e) {}
      this._quadBuf = null;
    }

    if (this.prog) {
      try { gl.deleteProgram(this.prog); } catch (_e) {}
      this.prog = null;
    }
    this.uni = null;
  }

  async loadSceneFromConfig(cfg, cfgUrl, tourEntry) {
    cfg = await hydrateMetadataFromEmbeddedAsset(cfg, cfgUrl);
    this.curSceneId = tourEntry ? tourEntry.id : cfg.scene.id;
    this.curSceneCfg = cfg;
    this.curSceneCfgUrl = cfgUrl;

    this.mode = cfg.mode;

    this.stereo = cfg.stereo || null;
    this.stereoMode = 'mono';
    if (this.btnStereo) {
      if (this.stereo && this.stereo.enabled && this.mode !== 'cubemap') {
        this.btnStereo.hidden = false;
        this.btnStereo.textContent = 'Stereo';
      } else {
        this.btnStereo.hidden = true;
      }
    }
    if (this._updateStereoBtn) this._updateStereoBtn();
    if (this.sceneTitleEl) {
      const t = (tourEntry && tourEntry.title) || cfg.scene.title || this.curSceneId;
      this.sceneTitleEl.textContent = t || 'AuraStitch Viewer';
    }

    // Determine initial view.
    const initView = resolveInitialView(tourEntry, cfg, null);

    this.yaw = 0;
    this.pitch = 0;
    this.fov = degToRad(75.0);
    if (initView) this.setViewDeg(initView);

    // Reset GPU resources (avoid leaks when switching scenes).
    this.cleanupGlResources();

    const gl = this.gl;
    if (!gl) throw new Error('WebGL not initialized');

    if (this.mode === 'cubemap') {
      await this.loadCubemap(gl, cfg, cfgUrl);
      this.buildHotspots(tourEntry ? tourEntry.hotspots : []);
      return;
    }

    await this.loadEquirect(gl, cfg, cfgUrl);
    this.buildHotspots(tourEntry ? tourEntry.hotspots : []);
  }

  buildHotspots(hotspots) {
    if (!this.hotspotsEl) return;
    this.hotspotEls = buildHotspotElements(this.hotspotsEl, hotspots || []);
    for (const h of this.hotspotEls) {
      h.el.addEventListener('click', async () => {
        const target = h.hs && h.hs.target_scene;
        if (target && this.tour) {
          await this.loadScene(String(target));
          if (h.hs && h.hs.target_view) this.setViewDeg(h.hs.target_view);
        }
      });
    }
  }

  async loadEquirect(gl, cfg, cfgUrl) {
    this.prog = createProgram(gl, VS_SRC, FS_EQUIRECT_STREAM);
    this.uni = setupQuad(gl, this.prog);
    this._quadBuf = this.uni.buf;
    gl.useProgram(this.prog);

    // Resolve scene-relative URLs.
    const baseUrl = new URL('.', new URL(cfgUrl, window.location.href));

    // Base texture: prefer a full equirect image if present.
    const eqPath = cfg.assets && cfg.assets.equirect ? String(cfg.assets.equirect) : null;
    if (eqPath) {
      const imgUrl = new URL(eqPath, baseUrl).toString();
      const img = await loadImage(imgUrl);
      this.baseTex = uploadTextureFromImage(gl, 0, img);
    } else if (cfg.deep_zoom_manifest) {
      const mfUrl = new URL(String(cfg.deep_zoom_manifest), baseUrl).toString();
      this.streamer = await DeepZoomStreamer.load(mfUrl, { mobile: this.mobile });
      this.baseTex = await this.streamer.buildBaseTexture(gl, 0, this.mobile ? 1024 : 1536);
    } else {
      throw new Error('missing equirect asset');
    }

    // Optional streaming overlay.
    if (!this.streamer && cfg.deep_zoom_manifest) {
      const mfUrl = new URL(String(cfg.deep_zoom_manifest), baseUrl).toString();
      this.streamer = await DeepZoomStreamer.load(mfUrl, { mobile: this.mobile });
      // Ensure base exists even if we also had a full image.
      if (!this.baseTex) {
        this.baseTex = await this.streamer.buildBaseTexture(gl, 0, this.mobile ? 1024 : 1536);
      }
    }

    // Set samplers.
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_base'), 0);
    // Window texture lives in unit 1.
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_win'), 1);

    // Optional stereo sources.
    const st = cfg.stereo;
    if (st && st.enabled) {
      if (st.layout === 'separate' && st.left && st.right) {
        const lUrl = new URL(String(st.left), baseUrl).toString();
        const rUrl = new URL(String(st.right), baseUrl).toString();
        const [li, ri] = await Promise.all([loadImage(lUrl), loadImage(rUrl)]);
        this.stereoTexL = uploadTextureFromImage(gl, 2, li);
        this.stereoTexR = uploadTextureFromImage(gl, 3, ri);
      } else if ((st.layout === 'sbs' || st.layout === 'ou') && st.combined) {
        const cUrl = new URL(String(st.combined), baseUrl).toString();
        const ci = await loadImage(cUrl);
        this.stereoCombinedTex = uploadTextureFromImage(gl, 2, ci);
      } else if (st.left && st.right) {
        // Fallback: treat as separate even if layout says combined.
        const lUrl = new URL(String(st.left), baseUrl).toString();
        const rUrl = new URL(String(st.right), baseUrl).toString();
        const [li, ri] = await Promise.all([loadImage(lUrl), loadImage(rUrl)]);
        this.stereoTexL = uploadTextureFromImage(gl, 2, li);
        this.stereoTexR = uploadTextureFromImage(gl, 3, ri);
      }
    }
  }

  async loadCubemap(gl, cfg, cfgUrl) {
    this.prog = createProgram(gl, VS_SRC, FS_CUBEMAP);
    this.uni = setupQuad(gl, this.prog);
    this._quadBuf = this.uni.buf;
    gl.useProgram(this.prog);

    const baseUrl = new URL('.', new URL(cfgUrl, window.location.href));
    const a = (cfg.assets && cfg.assets.cubemap) || {};
    const urls = {
      front: a.front,
      back: a.back,
      left: a.left,
      right: a.right,
      up: a.up,
      down: a.down,
    };
    for (const k of Object.keys(urls)) {
      if (!urls[k]) throw new Error(`missing cubemap asset: ${k}`);
    }

    const full = {};
    for (const k of Object.keys(urls)) full[k] = new URL(String(urls[k]), baseUrl).toString();
    const [front, back, left, right, up, down] = await Promise.all([
      loadImage(full.front),
      loadImage(full.back),
      loadImage(full.left),
      loadImage(full.right),
      loadImage(full.up),
      loadImage(full.down),
    ]);

    this.cubemapTex = {
      front: uploadTextureFromImage(gl, 0, front, gl.CLAMP_TO_EDGE),
      back: uploadTextureFromImage(gl, 1, back, gl.CLAMP_TO_EDGE),
      left: uploadTextureFromImage(gl, 2, left, gl.CLAMP_TO_EDGE),
      right: uploadTextureFromImage(gl, 3, right, gl.CLAMP_TO_EDGE),
      up: uploadTextureFromImage(gl, 4, up, gl.CLAMP_TO_EDGE),
      down: uploadTextureFromImage(gl, 5, down, gl.CLAMP_TO_EDGE),
    };

    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_front'), 0);
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_back'), 1);
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_left'), 2);
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_right'), 3);
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_up'), 4);
    gl.uniform1i(gl.getUniformLocation(this.prog, 'u_down'), 5);
  }

  setupInteraction() {
    const canvas = this.canvas;
    this._cleanupFns = [];

    const addListener = (target, type, handler, options) => {
      if (!target || !target.addEventListener) return;
      target.addEventListener(type, handler, options);
      this._cleanupFns.push(() => {
        try {
          target.removeEventListener(type, handler, options);
        } catch (_e) {
          // ignore
        }
      });
    };

    const resize = () => {
      const gl = this.gl;
      if (!gl) return;
      const dpr = Math.max(1, Math.min(2, window.devicePixelRatio || 1));
      const w = Math.floor(canvas.clientWidth * dpr);
      const h = Math.floor(canvas.clientHeight * dpr);
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
        gl.viewport(0, 0, w, h);
      }
    };
    this._resize = resize;

    const onPointerDown = (ev) => {
      this.dragging = true;
      this.lastX = ev.clientX;
      this.lastY = ev.clientY;
    };

    const onPointerMove = (ev) => {
      if (!this.dragging) return;
      const dx = ev.clientX - this.lastX;
      const dy = ev.clientY - this.lastY;
      this.lastX = ev.clientX;
      this.lastY = ev.clientY;
      const scale = this.fov / 900.0;
      this.yaw = wrapPi(this.yaw - dx * scale);
      this.pitch = clamp(this.pitch - dy * scale, degToRad(-85), degToRad(85));
    };

    const onPointerUp = () => {
      this.dragging = false;
    };

    const onWheel = (ev) => {
      ev.preventDefault();
      const delta = Math.sign(ev.deltaY);
      const step = degToRad(6.0);
      this.fov = clamp(this.fov + delta * step, degToRad(25), degToRad(110));
    };

    const touchDistance = (t0, t1) => {
      const dx = t0.clientX - t1.clientX;
      const dy = t0.clientY - t1.clientY;
      return Math.sqrt(dx * dx + dy * dy);
    };

    const onTouchMove = (ev) => {
      if (ev.touches && ev.touches.length === 2) {
        const d = touchDistance(ev.touches[0], ev.touches[1]);
        if (this.lastTouchDist !== null) {
          const ratio = this.lastTouchDist / Math.max(1, d);
          const target = this.fov * ratio;
          this.fov = clamp(target, degToRad(25), degToRad(110));
        }
        this.lastTouchDist = d;
      }
    };

    const onTouchEnd = (ev) => {
      if (!ev.touches || ev.touches.length < 2) {
        this.lastTouchDist = null;
      }
    };

    addListener(canvas, 'pointerdown', onPointerDown);
    addListener(window, 'pointermove', onPointerMove);
    addListener(window, 'pointerup', onPointerUp);
    addListener(canvas, 'wheel', onWheel, { passive: false });
    addListener(canvas, 'touchmove', onTouchMove, { passive: true });
    addListener(canvas, 'touchend', onTouchEnd, { passive: true });

    if (this.btnReset) {
        const onReset = () => {
          const cfg = this.curSceneCfg;
          const init = resolveInitialView(
            this.tour && this.curSceneId && this.sceneIndex.get(this.curSceneId)
            ? this.sceneIndex.get(this.curSceneId)
            : null,
          cfg,
          { yaw_deg: 0, pitch_deg: 0, roll_deg: 0, fov_deg: 75 }
          );
          this.setViewDeg(init);
        };
        addListener(this.btnReset, 'click', onReset);
    }

    if (this.btnFs) {
      const onFullscreen = async () => {
        await this.toggleFullscreen();
      };
      addListener(this.btnFs, 'click', onFullscreen);
    }

    const updateStereoBtn = () => {
      if (!this.btnStereo) return;
      if (!(this.stereo && this.stereo.enabled) || this.mode === 'cubemap') {
        this.btnStereo.hidden = true;
        return;
      }
      this.btnStereo.hidden = false;
      this.btnStereo.textContent = this.stereoMode === 'stereo' ? 'Mono' : 'Stereo';
    };
    this._updateStereoBtn = updateStereoBtn;
    updateStereoBtn();

    if (this.btnStereo) {
      const onStereo = () => {
        this.stereoMode = this.stereoMode === 'stereo' ? 'mono' : 'stereo';
        updateStereoBtn();
      };
      addListener(this.btnStereo, 'click', onStereo);
    }

    const onKeyDown = (ev) => {
      if (!ev || !ev.key) return;
      if (String(ev.key).toLowerCase() === 's') {
        if (this.stereo && this.stereo.enabled && this.mode !== 'cubemap') {
          this.stereoMode = this.stereoMode === 'stereo' ? 'mono' : 'stereo';
          updateStereoBtn();
        }
      }
    };
    addListener(window, 'keydown', onKeyDown);

    addListener(window, 'resize', resize);
  }

  startLoop() {
    const frame = () => {
      const gl = this.gl;
      if (!gl || !this.prog || !this.uni) {
        this._raf = requestAnimationFrame(frame);
        return;
      }

      this._resize();
      gl.useProgram(this.prog);
      gl.uniform1f(this.uni.uYaw, this.yaw);
      gl.uniform1f(this.uni.uPitch, this.pitch);
      gl.uniform1f(this.uni.uRoll, this.roll);
      gl.uniform1f(this.uni.uFov, this.fov);

      const doStereo =
        this.mode !== 'cubemap' &&
        this.stereoMode === 'stereo' &&
        this.stereo &&
        this.stereo.enabled;

      let streamInfo = null;
      if (!doStereo && this.streamer && this.mode !== 'cubemap') {
        // Update streaming window.
        const tex = this.streamer.updateWindow(
          gl,
          1,
          this.yaw,
          this.pitch,
          this.roll,
          this.fov,
          this.canvas.width,
          this.canvas.height,
          this.mobile
        );
        if (tex) this.winTex = tex;
        const wp = this.streamer.winParams;
        gl.uniform1f(this.uni.uUseWin, wp.use);
        gl.uniform1f(this.uni.uWinUc, wp.uc);
        gl.uniform1f(this.uni.uWinUSpan, wp.uspan);
        gl.uniform1f(this.uni.uWinV0, wp.v0);
        gl.uniform1f(this.uni.uWinVSpan, wp.vspan);
        const st = this.streamer.stats;
        streamInfo = `Tiles L${st.level} ${st.ready}/${st.wanted}`;
      } else if (this.mode !== 'cubemap') {
        gl.uniform1f(this.uni.uUseWin, 0.0);
        gl.uniform1f(this.uni.uWinUc, 0.0);
        gl.uniform1f(this.uni.uWinUSpan, 1.0);
        gl.uniform1f(this.uni.uWinV0, 0.0);
        gl.uniform1f(this.uni.uWinVSpan, 1.0);
      }

      const drawEquirect = (tex, vpX, vpW, vpH, rect) => {
        gl.viewport(vpX, 0, vpW, vpH);
        gl.uniform2f(this.uni.uRes, vpW, vpH);
        if (this.uni.uTexU0) gl.uniform1f(this.uni.uTexU0, rect.u0);
        if (this.uni.uTexUSpan) gl.uniform1f(this.uni.uTexUSpan, rect.uspan);
        if (this.uni.uTexV0) gl.uniform1f(this.uni.uTexV0, rect.v0);
        if (this.uni.uTexVSpan) gl.uniform1f(this.uni.uTexVSpan, rect.vspan);
        gl.activeTexture(gl.TEXTURE0);
        gl.bindTexture(gl.TEXTURE_2D, tex);
        gl.drawArrays(gl.TRIANGLES, 0, 6);
      };

      if (this.mode === 'cubemap') {
        gl.viewport(0, 0, this.canvas.width, this.canvas.height);
        gl.uniform2f(this.uni.uRes, this.canvas.width, this.canvas.height);
        gl.drawArrays(gl.TRIANGLES, 0, 6);
      } else if (doStereo) {
        const w = this.canvas.width;
        const h = this.canvas.height;
        const halfW = Math.floor(w / 2);
        const wR = w - halfW;

        const st = this.stereo;
        const stereoSourceMode = selectStereoSourceMode(st, !!this.stereoCombinedTex, !!(this.stereoTexL && this.stereoTexR));
        if (stereoSourceMode === 'separate' && this.stereoTexL && this.stereoTexR) {
          drawEquirect(this.stereoTexL, 0, halfW, h, { u0: 0, uspan: 1, v0: 0, vspan: 1 });
          drawEquirect(this.stereoTexR, halfW, wR, h, { u0: 0, uspan: 1, v0: 0, vspan: 1 });
        } else if (stereoSourceMode === 'combined' && this.stereoCombinedTex) {
          const tex = this.stereoCombinedTex;
          const rectL =
            st.layout === 'sbs'
              ? { u0: 0, uspan: 0.5, v0: 0, vspan: 1 }
              : { u0: 0, uspan: 1, v0: 0, vspan: 0.5 };
          const rectR =
            st.layout === 'sbs'
              ? { u0: 0.5, uspan: 0.5, v0: 0, vspan: 1 }
              : { u0: 0, uspan: 1, v0: 0.5, vspan: 0.5 };
          drawEquirect(tex, 0, halfW, h, rectL);
          drawEquirect(tex, halfW, wR, h, rectR);
        } else if (this.baseTex) {
          drawEquirect(this.baseTex, 0, halfW, h, { u0: 0, uspan: 1, v0: 0, vspan: 1 });
          drawEquirect(this.baseTex, halfW, wR, h, { u0: 0, uspan: 1, v0: 0, vspan: 1 });
        }
      } else {
        // Mono.
        const st = this.stereo;
        const stereoSourceMode = selectStereoSourceMode(st, !!this.stereoCombinedTex, !!(this.stereoTexL && this.stereoTexR));
        if (st && st.enabled && stereoSourceMode === 'combined' && this.stereoCombinedTex) {
          const tex = this.stereoCombinedTex;
          const rect =
            st.layout === 'sbs'
              ? { u0: 0, uspan: 0.5, v0: 0, vspan: 1 }
              : { u0: 0, uspan: 1, v0: 0, vspan: 0.5 };
          drawEquirect(tex, 0, this.canvas.width, this.canvas.height, rect);
        } else if (st && st.enabled && stereoSourceMode === 'separate' && this.stereoTexL) {
          drawEquirect(this.stereoTexL, 0, this.canvas.width, this.canvas.height, {
            u0: 0,
            uspan: 1,
            v0: 0,
            vspan: 1,
          });
        } else {
          drawEquirect(this.baseTex, 0, this.canvas.width, this.canvas.height, {
            u0: 0,
            uspan: 1,
            v0: 0,
            vspan: 1,
          });
        }
      }

      // HUD
      if (this.metaEl) {
        this.metaEl.textContent = describeMeta(
          this.curSceneCfg,
          this.yaw,
          this.pitch,
          this.roll,
          this.fov,
          streamInfo
        );
      }

      // Hotspots
      if (this.hotspotsEl && this.hotspotEls.length > 0) {
        if (doStereo) {
          for (const h of this.hotspotEls) h.el.style.display = 'none';
        } else {
          for (const h of this.hotspotEls) {
            const hs = h.hs;
            const p = hotspotToScreen(
              hs.yaw_deg,
              hs.pitch_deg,
              this.yaw,
              this.pitch,
              this.roll,
              this.fov,
              this.canvas.clientWidth,
              this.canvas.clientHeight
            );
            if (!p) {
              h.el.style.display = 'none';
              continue;
            }
            h.el.style.display = 'grid';
            h.el.style.left = `${p.x}px`;
            h.el.style.top = `${p.y}px`;
          }
        }
      }

      this._raf = requestAnimationFrame(frame);
    };
    this._raf = requestAnimationFrame(frame);
  }

  destroy() {
    if (this._raf) {
      try {
        cancelAnimationFrame(this._raf);
      } catch (_e) {
        // ignore
      }
      this._raf = 0;
    }
    this.cleanupGlResources();
    for (const fn of this._cleanupFns) {
      try {
        fn();
      } catch (_e) {
        // ignore
      }
    }
    this._cleanupFns = [];
    this.dragging = false;
    this.lastTouchDist = null;
  }
}

export const AuraStitchViewer = {
  API_VERSION: 1,
  __test: {
    Viewer,
    normalizeStereoConfig,
    normalizeSceneConfig,
    resolveInitialView,
    selectStereoSourceMode,
    extractEmbeddedMetadataFromBytes,
  },
  async create(opts) {
    const v = new Viewer(opts || {});
    await v.init();
    return v;
  },
};

// Also expose on window for non-module embeds.
try {
  window.AuraStitchViewer = AuraStitchViewer;
} catch (_e) {
  // ignore
}

// Auto-start when used as the standalone bundle viewer.
// Guarded so the module can be imported in non-browser environments (e.g. CI smoke checks).
const _HAS_DOM =
  typeof document !== 'undefined' &&
  typeof window !== 'undefined' &&
  !!(document && document.querySelector);
if (_HAS_DOM) {
  const AUTOSTART = document.querySelector(
    'meta[name="aurastitch-viewer"][content="standalone"]'
  );
  if (AUTOSTART) {
    AuraStitchViewer.create({ container: document.getElementById('app') || document.body }).catch(
      (e) => {
        const pre = document.createElement('pre');
        pre.style.whiteSpace = 'pre-wrap';
        pre.style.padding = '16px';
        pre.textContent = String(e && e.stack ? e.stack : e);
        document.body.innerHTML = '';
        document.body.appendChild(pre);
      }
    );
  }
}
