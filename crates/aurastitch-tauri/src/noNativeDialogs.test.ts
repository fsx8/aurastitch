import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vite-plus/test";

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === "test") continue;
      if (entry.name === "node_modules") continue;
      out.push(...walk(p));
    } else {
      out.push(p);
    }
  }
  return out;
}

describe("prompt-free regression gate", () => {
  it("does not use window.prompt/confirm/alert in shipping UI code", () => {
    const root = path.join(process.cwd(), "src");
    const files = walk(root).filter((p) => {
      const ext = path.extname(p);
      if (!([".ts", ".tsx", ".js", ".jsx"] as const).includes(ext as any)) return false;
      if (
        p.endsWith(".test.ts") ||
        p.endsWith(".test.tsx") ||
        p.endsWith(".test.js") ||
        p.endsWith(".test.jsx")
      )
        return false;
      return true;
    });

    const offenders: { file: string; line: number; text: string }[] = [];
    const re = /\bwindow\.(prompt|confirm|alert)\b/;
    for (const f of files) {
      const txt = fs.readFileSync(f, "utf8");
      if (!re.test(txt)) continue;
      const lines = txt.split(/\r?\n/g);
      for (let i = 0; i < lines.length; i++) {
        if (lines[i].match(re)) {
          offenders.push({
            file: path.relative(process.cwd(), f),
            line: i + 1,
            text: lines[i].trim(),
          });
        }
      }
    }

    expect(offenders).toEqual([]);
  });

  it("does not use generic dialogs.prompt callsites in shipping UI code", () => {
    const root = path.join(process.cwd(), "src");
    const files = walk(root).filter((p) => {
      const ext = path.extname(p);
      if (!([".ts", ".tsx", ".js", ".jsx"] as const).includes(ext as any)) return false;
      if (
        p.endsWith(".test.ts") ||
        p.endsWith(".test.tsx") ||
        p.endsWith(".test.js") ||
        p.endsWith(".test.jsx")
      )
        return false;
      if (p.endsWith(path.join("components", "dialogs", "useDialogs.tsx"))) return false;
      if (p.endsWith(path.join("components", "dialogs", "PromptDialog.tsx"))) return false;
      return true;
    });

    const offenders: { file: string; line: number; text: string }[] = [];
    const re = /\bdialogs\.prompt\s*\(/;
    for (const f of files) {
      const txt = fs.readFileSync(f, "utf8");
      if (!re.test(txt)) continue;
      const lines = txt.split(/\r?\n/g);
      for (let i = 0; i < lines.length; i++) {
        if (lines[i].match(re)) {
          offenders.push({
            file: path.relative(process.cwd(), f),
            line: i + 1,
            text: lines[i].trim(),
          });
        }
      }
    }

    expect(offenders).toEqual([]);
  });
});
