/* Shows the river panorama in several projections and moves between them. The
 * picture is a cylinder; each projection says which direction a point of the
 * screen looks in, and the picture is read in that direction. */

const vertex = `attribute vec2 a; void main() { gl_Position = vec4(a, 0., 1.); }`;
const fragment = `#extension GL_OES_standard_derivatives : enable
precision highp float;
uniform sampler2D picture;
uniform vec2 size;
uniform vec4 viewA, viewB; // middle x, middle y, half width
uniform int kindA, kindB;
uniform float t;
const float PI = 3.14159265;
const vec4 AREA = vec4(-1.1666, 1.1666, .2681, -.2396); // left, right, top, bottom of the cylinder

vec3 look(int kind, vec2 p) {
  if (kind == 0) return vec3(p, 1.);
  if (kind == 1) return vec3(sin(p.x), p.y, cos(p.x)) * step(abs(p.x), PI);
  if (kind == 2) return vec3(sin(p.x) * cos(p.y), sin(p.y), cos(p.x) * cos(p.y)) * step(abs(p.x), PI) * step(abs(p.y), PI / 2.);
  if (kind == 3) { float l = 2. * atan(p.x / 2.); float s = 2. / (1. + cos(l)); float f = atan(p.y / s); return vec3(sin(l) * cos(f), sin(f), cos(l) * cos(f)); }
  float r = max(length(p), 1e-5); float a = 2. * atan(r / 2.);
  if (kind == 4) return vec3(sin(a) * p.x / r, sin(a) * p.y / r, cos(a));
  return vec3(sin(a) * p.x / r, -cos(a), sin(a) * p.y / r);
}
float line(float v, float step_) {
  float w = fwidth(v / step_);
  if (w > .5) return 0.;
  float d = abs(fract(v / step_ + .5) - .5) / w;
  return 1. - smoothstep(.5, 1.5, d);
}
void main() {
  vec2 s = (gl_FragCoord.xy - size / 2.) / (size.x / 2.);
  vec3 a = look(kindA, viewA.xy + s * viewA.z), b = look(kindB, viewB.xy + s * viewB.z);
  if (dot(a, a) < 1e-6) a = b;
  if (dot(b, b) < 1e-6) b = a;
  if (dot(a, a) < 1e-6) { gl_FragColor = vec4(0.); return; }
  vec3 d = normalize(mix(normalize(a), normalize(b), t));
  float lon = atan(d.x, d.z), high = d.y / max(length(d.xz), 1e-4), lat = asin(clamp(d.y, -1., 1.));
  float grid = max(line(degrees(lat), 10.), abs(lat) < 1.38 ? line(degrees(lon), 10.) : 0.);
  vec2 uv = vec2((lon - AREA.x) / (AREA.y - AREA.x), (AREA.z - high) / (AREA.z - AREA.w));
  vec2 soft = vec2(fwidth(high) / (AREA.z - AREA.w));
  bool in_ = uv.x > 0. && uv.x < 1. && uv.y > 0. && uv.y < 1.;
  vec4 colour = vec4(.43, .73, .886, 1.) * grid * .34;
  if (in_) { vec3 c = texture2D(picture, uv).rgb; colour = vec4(mix(c, vec3(.65, .84, .93), grid * .30), 1.); }
  gl_FragColor = colour;
}`;

const kinds = ['flat', 'cylinder', 'sphere', 'vedutismo', 'stereographic', 'planet'];
/** Middle and half size of what the picture covers, in the units of each projection. */
const covers: Record<string, [number, number, number, number]> = {
  flat: [0, 0.03, 2.36, 0.72],
  cylinder: [0, 0.014, 1.1666, 0.255],
  sphere: [0, 0.013, 1.1666, 0.25],
  vedutismo: [0, 0.016, 1.32, 0.33],
  stereographic: [0, 0.02, 1.32, 0.33],
  planet: [0, 1.62, 2.42, 1.02],
};

export function bend(canvas: HTMLCanvasElement, ready: () => void) {
  const gl = canvas.getContext('webgl', { antialias: false, premultipliedAlpha: true });
  if (!gl || !gl.getExtension('OES_standard_derivatives')) return undefined;
  const program = gl.createProgram()!;
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
    const shader = gl.createShader(type)!;
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) console.error(gl.getShaderInfoLog(shader));
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return undefined;
  gl.useProgram(program);
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.bindAttribLocation(program, 0, 'a');
  gl.vertexAttribPointer(gl.getAttribLocation(program, 'a'), 2, gl.FLOAT, false, 0, 0);
  const at = (name: string) => gl.getUniformLocation(program, name);

  let from = 'cylinder', to = 'cylinder', t = 1, loaded = false, raf = 0;
  const viewOf = (kind: string) => {
    const [x, y, w, h] = covers[kind];
    const ratio = canvas.width / canvas.height;
    return [x, y, Math.max(w / 0.93, (h * ratio) / 0.94), 0];
  };
  const draw = () => {
    if (!loaded) return;
    gl.viewport(0, 0, canvas.width, canvas.height);
    gl.uniform2f(at('size'), canvas.width, canvas.height);
    gl.uniform4fv(at('viewA'), viewOf(from));
    gl.uniform4fv(at('viewB'), viewOf(to));
    gl.uniform1i(at('kindA'), kinds.indexOf(from));
    gl.uniform1i(at('kindB'), kinds.indexOf(to));
    gl.uniform1f(at('t'), t);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
  const fit = () => {
    const dpr = Math.min(2, devicePixelRatio || 1);
    canvas.width = Math.max(1, canvas.clientWidth * dpr);
    canvas.height = Math.max(1, canvas.clientHeight * dpr);
    draw();
  };
  const image = new Image();
  image.onload = () => {
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGB, gl.RGB, gl.UNSIGNED_BYTE, image);
    gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    const sharp = gl.getExtension('EXT_texture_filter_anisotropic');
    if (sharp) gl.texParameteri(gl.TEXTURE_2D, sharp.TEXTURE_MAX_ANISOTROPY_EXT, 4);
    loaded = true;
    ready();
    fit();
    new ResizeObserver(fit).observe(canvas);
  };
  const big = canvas.parentElement!.clientWidth * (devicePixelRatio || 1) > 1100 && gl.getParameter(gl.MAX_TEXTURE_SIZE) >= 4096;
  image.src = big ? '/river/whole.webp' : '/river/whole-small.webp';

  return {
    show(kind: string) {
      cancelAnimationFrame(raf);
      from = to;
      to = kind;
      const ms = matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 900;
      const start = performance.now();
      const step = (now: number) => {
        const v = ms ? Math.min(1, (now - start) / ms) : 1;
        t = v < 0.5 ? 4 * v ** 3 : 1 - (2 - 2 * v) ** 3 / 2;
        draw();
        if (v < 1) raf = requestAnimationFrame(step);
      };
      step(start);
    },
  };
}
