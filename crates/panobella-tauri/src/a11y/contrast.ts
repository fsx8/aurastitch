function parseHexColor(hex: string): { r: number; g: number; b: number } {
  const s = hex.trim().replace(/^#/, "");
  if (s.length === 3) {
    const r = parseInt(s[0] + s[0], 16);
    const g = parseInt(s[1] + s[1], 16);
    const b = parseInt(s[2] + s[2], 16);
    if ([r, g, b].some((v) => !Number.isFinite(v))) throw new Error(`invalid hex: ${hex}`);
    return { r, g, b };
  }
  if (s.length === 6) {
    const r = parseInt(s.slice(0, 2), 16);
    const g = parseInt(s.slice(2, 4), 16);
    const b = parseInt(s.slice(4, 6), 16);
    if ([r, g, b].some((v) => !Number.isFinite(v))) throw new Error(`invalid hex: ${hex}`);
    return { r, g, b };
  }
  throw new Error(`invalid hex length: ${hex}`);
}

function parseRgbColor(input: string): { r: number; g: number; b: number } {
  const match = input
    .trim()
    .match(
      /^rgba?\(\s*([0-9]*\.?[0-9]+)\s*[,\s]\s*([0-9]*\.?[0-9]+)\s*[,\s]\s*([0-9]*\.?[0-9]+)(?:\s*[/,]\s*[0-9]*\.?[0-9]+)?\s*\)$/i,
    );
  if (!match) throw new Error(`invalid rgb color: ${input}`);
  const [r, g, b] = [match[1], match[2], match[3]].map((value) => Number(value));
  if ([r, g, b].some((value) => !Number.isFinite(value)))
    throw new Error(`invalid rgb color: ${input}`);
  return {
    r: Math.max(0, Math.min(255, Math.round(r))),
    g: Math.max(0, Math.min(255, Math.round(g))),
    b: Math.max(0, Math.min(255, Math.round(b))),
  };
}

function linearToSrgb(linear: number): number {
  const clamped = Math.max(0, Math.min(1, linear));
  if (clamped <= 0.0031308) return 12.92 * clamped;
  return 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
}

function parseOklchColor(input: string): { r: number; g: number; b: number } {
  const match = input.trim().match(/^oklch\((.+)\)$/i);
  if (!match) throw new Error(`invalid oklch color: ${input}`);
  const noAlpha = match[1].split("/")[0].trim();
  const parts = noAlpha.split(/\s+/);
  if (parts.length < 3) throw new Error(`invalid oklch color: ${input}`);

  const lRaw = parts[0];
  const cRaw = parts[1];
  const hRaw = parts[2];

  const l = lRaw.endsWith("%") ? Number(lRaw.slice(0, -1)) / 100 : Number(lRaw);
  const c = Number(cRaw);
  const h = Number(hRaw);
  if (![l, c, h].every((value) => Number.isFinite(value)))
    throw new Error(`invalid oklch color: ${input}`);

  const hr = (h * Math.PI) / 180;
  const a = c * Math.cos(hr);
  const b = c * Math.sin(hr);

  const lPrime = l + 0.3963377774 * a + 0.2158037573 * b;
  const mPrime = l - 0.1055613458 * a - 0.0638541728 * b;
  const sPrime = l - 0.0894841775 * a - 1.291485548 * b;

  const l3 = lPrime ** 3;
  const m3 = mPrime ** 3;
  const s3 = sPrime ** 3;

  const rLinear = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
  const gLinear = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
  const bLinear = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3;

  return {
    r: Math.round(linearToSrgb(rLinear) * 255),
    g: Math.round(linearToSrgb(gLinear) * 255),
    b: Math.round(linearToSrgb(bLinear) * 255),
  };
}

function parseColor(input: string): { r: number; g: number; b: number } {
  const color = input.trim();
  if (color.startsWith("#")) return parseHexColor(color);
  if (/^rgba?\(/i.test(color)) return parseRgbColor(color);
  if (/^oklch\(/i.test(color)) return parseOklchColor(color);
  throw new Error(`unsupported color format: ${input}`);
}

function srgbToLinear(c: number): number {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4);
}

function relativeLuminance(color: string): number {
  const { r, g, b } = parseColor(color);
  const rl = srgbToLinear(r);
  const gl = srgbToLinear(g);
  const bl = srgbToLinear(b);
  return 0.2126 * rl + 0.7152 * gl + 0.0722 * bl;
}

export function contrastRatio(foregroundColor: string, backgroundColor: string): number {
  const l1 = relativeLuminance(foregroundColor);
  const l2 = relativeLuminance(backgroundColor);
  const lighter = Math.max(l1, l2);
  const darker = Math.min(l1, l2);
  return (lighter + 0.05) / (darker + 0.05);
}
