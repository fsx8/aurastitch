import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vite-plus/test";
import { PT_THEMES } from "../workbench/tokens";

// The interface has no violet: the accent is a color of the logo, everything
// else is neutral or a status color. This looks at the hue of every color
// written in the sources, not at its name.
const root = path.resolve(import.meta.dirname, "../..");
const files: Record<string, string> = {};
for (const dir of ["src", "../aurastitch-cli/assets/web_viewer"]) {
  for (const name of fs.readdirSync(path.join(root, dir), { recursive: true, encoding: "utf8" })) {
    if (/\.(css|tsx?|html|js)$/.test(name)) {
      files[`${dir}/${name}`] = fs.readFileSync(path.join(root, dir, name), "utf8");
    }
  }
}
files["index.html"] = fs.readFileSync(path.join(root, "index.html"), "utf8");

function isViolet(r: number, g: number, b: number): boolean {
  const max = Math.max(r, g, b);
  const chroma = max - Math.min(r, g, b);
  if (chroma < 20) return false;
  const sector =
    max === r
      ? ((g - b) / chroma + 6) % 6
      : max === g
        ? (b - r) / chroma + 2
        : (r - g) / chroma + 4;
  return sector * 60 >= 255 && sector * 60 <= 320;
}

function violets(text: string): string[] {
  const found: string[] = [];
  for (const [color, hex] of text.matchAll(/#([\da-f]{8}|[\da-f]{6}|[\da-f]{3,4})\b/gi)) {
    const full = hex.length < 6 ? hex.replace(/./g, "$&$&") : hex;
    const [r, g, b] = [0, 2, 4].map((at) => parseInt(full.slice(at, at + 2), 16));
    if (isViolet(r, g, b)) found.push(color);
  }
  for (const [color, r, g, b] of text.matchAll(/rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)/gi)) {
    if (isViolet(Number(r), Number(g), Number(b))) found.push(color);
  }
  for (const [color, hue] of text.matchAll(/hsla?\(\s*([\d.]+)/gi)) {
    if (Number(hue) >= 255 && Number(hue) <= 320) found.push(color);
  }
  // The same hues sit elsewhere on the oklch circle.
  for (const [color, chroma, hue] of text.matchAll(/oklch\(\s*[\d.]+%?\s+([\d.]+)\s+([\d.]+)/gi)) {
    if (Number(chroma) > 0.03 && Number(hue) >= 280 && Number(hue) <= 345) found.push(color);
  }
  for (const [name] of text.matchAll(
    /(?:[:\s"'-])(?:violet|purple|fuchsia|indigo|orchid|rebeccapurple)(?=[-;"'\s])/gi,
  )) {
    found.push(name.trim());
  }
  return found;
}

describe("no violet", () => {
  it("finds the violets it is there for", () => {
    expect(violets("a { color: #7f45cc }")).toHaveLength(1);
    expect(violets("rgb(195 164 247 / 0.5)")).toHaveLength(1);
    expect(violets('className="bg-violet-500"')).toHaveLength(1);
    expect(violets("#2390cc #e5557f #f99656 #888888")).toEqual([]);
  });

  it("has none in the app and in the web viewer", () => {
    const names = Object.keys(files);
    expect(names.some((name) => name.endsWith("web_viewer/theme.css"))).toBe(true);
    expect(names.length).toBeGreaterThan(100);
    const found = names
      .filter((name) => !name.endsWith("hue.test.ts"))
      .flatMap((name) => violets(files[name]).map((color) => `${name}: ${color}`));
    expect(found).toEqual([]);
  });
});

describe("accents", () => {
  it("are the same in theme.css and tokens.ts", () => {
    const css = files["src/workbench/theme.css"];
    for (const [theme, t] of Object.entries(PT_THEMES)) {
      const [scheme, accent] = theme.split(" ");
      const selector = `${scheme === "light" ? 'html[data-theme="light"]' : "\nhtml"}[data-accent="${accent}"] {`;
      const start = css.indexOf(selector);
      expect(start, theme).toBeGreaterThan(0);
      const block = css.slice(start, css.indexOf("}", start));
      const names: Array<[string, string]> = [
        ["--pt-accent-active-icon", t.accentActiveIcon],
        ["--pt-selection", t.selection],
        ["--pt-on-accent", t.onAccent],
        ["--pt-selection-soft", t.selectionSoft],
        ["--pt-focus-ring", t.focusRing],
        ["--pt-active-mark", t.activeMark],
        ["--pt-link", t.link],
        ["--pw-mark", t.pictureMark],
        ["--pw-primary-hover", t.picturePrimaryHover],
      ];
      if (block.includes("--pt-danger")) names.push(["--pt-danger", t.danger]);
      if (block.includes("--pt-warn")) names.push(["--pt-warn", t.warn]);
      for (const [name, value] of names) {
        expect(block, theme).toContain(`  ${name}: ${value};`);
      }
    }
  });
});
