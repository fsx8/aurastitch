import fs from "node:fs";
import path from "node:path";

const SRC_DIR = path.resolve("src");
const OUT_PATH = path.resolve("src/i18n/locales/en.json");

function walk(dir) {
  const out = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...walk(p));
    } else {
      out.push(p);
    }
  }
  return out;
}

function extractKeysFromFile(contents) {
  const keys = [];
  // Only extract literal keys: tr("...") and k("...")
  const re = /\b(?:tr|k)\(\s*"((?:[^"\\]|\\.)*)"/g;
  for (;;) {
    const m = re.exec(contents);
    if (!m) break;
    try {
      const raw = m[1];
      const decoded = JSON.parse(`"${raw}"`);
      if (typeof decoded === "string" && decoded.trim()) {
        keys.push(decoded);
      }
    } catch {
      // ignore
    }
  }
  return keys;
}

const files = walk(SRC_DIR).filter((p) => p.endsWith(".ts") || p.endsWith(".tsx"));
const all = new Set();
for (const file of files) {
  const text = fs.readFileSync(file, "utf8");
  for (const k of extractKeysFromFile(text)) all.add(k);
}

const keys = Array.from(all);
keys.sort((a, b) => a.localeCompare(b));

const payload = {
  version: 1,
  locale: "en",
  strings: Object.fromEntries(keys.map((k) => [k, k])),
};

fs.mkdirSync(path.dirname(OUT_PATH), { recursive: true });
fs.writeFileSync(OUT_PATH, JSON.stringify(payload, null, 2) + "\n", "utf8");
console.log(`wrote ${OUT_PATH} (${keys.length} keys)`);
