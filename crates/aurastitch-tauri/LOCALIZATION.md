# AuraStitch UI localization (i18n)

## Locale files

- Locale files live in `crates/aurastitch-tauri/src/i18n/locales/`.
- Format (v1):
  - `version`: schema version (must be `1`).
  - `locale`: locale code (e.g. `en`, `es`, `fr`).
  - `strings`: map of message keys to translated strings.

Keys are the English source strings.

## Extract / update English keys

Run:

```bash
cd crates/aurastitch-tauri
pnpm run i18n:extract
```

This regenerates `crates/aurastitch-tauri/src/i18n/locales/en.json` by scanning for `tr("...")` and `k("...")` keys in `src/`.

## Add a new locale

1. Copy `crates/aurastitch-tauri/src/i18n/locales/en.json` to a new file, e.g. `de.json`.
2. Set `locale` to the new code.
3. Translate the values in `strings`.
4. Restart the frontend dev server or rebuild. Locale JSON files are discovered automatically at runtime.
5. Optionally add a friendlier display name in `crates/aurastitch-tauri/src/i18n/index.tsx` if you do not want the locale code shown in the language picker.

Notes:

- Keep placeholders unchanged (e.g. `{file}`, `{status}`, `{name}`).
- Prefer sentence case matching the English keys.

## CI / validation

`pnpm test` runs locale validation that checks:

- locale files conform to schema v1
- every locale file contains exactly the same keys as English
- no empty translations
- `en.json` stays in sync with the current `tr("...")` / `k("...")` keys in `src/`

## RTL / bidi

The UI currently targets LTR languages (English/Spanish/French). RTL/bidi support is not implemented yet (direction switching, mirroring, and per-component adjustments remain future work).
