import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

function sourceDir(): string {
  return path.join(path.dirname(fileURLToPath(import.meta.url)), "..");
}

function englishLocalePath(): string {
  return path.join(path.dirname(fileURLToPath(import.meta.url)), "locales", "en.json");
}

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walk(fullPath));
    } else {
      out.push(fullPath);
    }
  }
  return out;
}

function extractKeysFromFile(contents: string): string[] {
  const keys: string[] = [];
  const re = /\b(?:tr|k)\(\s*"((?:[^"\\]|\\.)*)"/g;
  for (;;) {
    const match = re.exec(contents);
    if (!match) break;
    try {
      const decoded = JSON.parse(`"${match[1]}"`);
      if (typeof decoded === "string" && decoded.trim()) {
        keys.push(decoded);
      }
    } catch {
      // ignore malformed literals
    }
  }
  return keys;
}

function extractSourceKeys(): string[] {
  const files = walk(sourceDir()).filter(
    (filePath) => filePath.endsWith(".ts") || filePath.endsWith(".tsx"),
  );
  const keys = new Set<string>();
  for (const filePath of files) {
    const text = fs.readFileSync(filePath, "utf8");
    for (const key of extractKeysFromFile(text)) {
      keys.add(key);
    }
  }
  return Array.from(keys).sort((a, b) => a.localeCompare(b));
}

describe("english locale extraction sync", () => {
  it("matches the current tr()/k() keys in src", () => {
    const extracted = extractSourceKeys();
    const english = JSON.parse(fs.readFileSync(englishLocalePath(), "utf8")) as {
      strings: Record<string, string>;
    };
    const localeKeys = Object.keys(english.strings).sort((a, b) => a.localeCompare(b));

    expect(localeKeys).toEqual(extracted);
  });
});
