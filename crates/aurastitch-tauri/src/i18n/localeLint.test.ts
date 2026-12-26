import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

type LocaleFileV1 = {
  version: 1;
  locale: string;
  strings: Record<string, string>;
};

function localesDir(): string {
  return path.join(path.dirname(fileURLToPath(import.meta.url)), "locales");
}

function readLocaleFiles(): LocaleFileV1[] {
  return fs
    .readdirSync(localesDir())
    .filter((name) => name.endsWith(".json"))
    .sort((a, b) => a.localeCompare(b))
    .map(
      (name) => JSON.parse(fs.readFileSync(path.join(localesDir(), name), "utf8")) as LocaleFileV1,
    );
}

function asV1(value: LocaleFileV1): LocaleFileV1 {
  expect(value).toBeTruthy();
  expect(value.version).toBe(1);
  expect(typeof value.locale).toBe("string");
  expect(value.strings && typeof value.strings === "object").toBe(true);
  return value;
}

function keysOf(file: LocaleFileV1): string[] {
  return Object.keys(file.strings).sort((a, b) => a.localeCompare(b));
}

describe("locale files", () => {
  it("match schema v1", () => {
    const files = readLocaleFiles().map(asV1);
    expect(files.length).toBeGreaterThan(0);
    expect(files.some((file) => file.locale === "en")).toBe(true);
    for (const file of files) {
      expect(file.locale.trim().length).toBeGreaterThan(0);
    }
  });

  it("are complete vs english", () => {
    const files = readLocaleFiles().map(asV1);
    const english = files.find((file) => file.locale === "en");
    expect(english).toBeTruthy();
    const enKeys = keysOf(english!);

    for (const file of files) {
      expect(keysOf(file)).toEqual(enKeys);
    }
  });

  it("do not contain empty values", () => {
    for (const file of readLocaleFiles().map(asV1)) {
      for (const [k, v] of Object.entries(file.strings)) {
        expect(typeof k).toBe("string");
        expect(typeof v).toBe("string");
        expect(v.trim().length).toBeGreaterThan(0);
      }
    }
  });
});
