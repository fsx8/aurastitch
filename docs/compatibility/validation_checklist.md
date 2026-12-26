# Release Validation Checklist

This checklist is designed to be repeatable and largely headless.

## 1) Generate a tiny fixture export

```bash
mkdir -p out/m24_validate

# Generate a tiny deterministic sample project.
cargo run -p aurastitch-cli -- sample smoke-pack-tiny --out-dir out/m24_validate

# Export a Photo Sphere-friendly JPEG (2:1 spherical) with embedded XMP + ICC.
cargo run -p aurastitch-cli -- export \
  --project out/m24_validate/tutorial_tiny/project.json \
  --out out/m24_validate/tutorial_tiny/equirect.jpg \
  --format jpg
```

## 2) Run the validation script

```bash
cargo run -p aurastitch-cli -- validate \
  --input out/m24_validate/tutorial_tiny/equirect.jpg \
  --expect-photosphere \
  --expect-icc \
  --policy aura-export \
  --out out/m24_validate/validation_report.json
```

## 3) Validate interchange fixtures

```bash
cargo run -p aurastitch-cli -- validate \
  --input crates/aurastitch-core/tests/fixtures/pto/minimal.pto \
  --out out/m24_validate/pto_report.json
```

## 4) Validate a BigTIFF / tiled-friendly output path

```bash
cargo run -p aurastitch-cli -- export \
  --project out/m24_validate/tutorial_tiny/project.json \
  --out out/m24_validate/equirect.tiff \
  --format tiff16 \
  --bigtiff on

cargo run -p aurastitch-cli -- validate \
  --input out/m24_validate/equirect.tiff \
  --out out/m24_validate/tiff_report.json
```

## 5) Attach artifacts

Attach these files to CI artifacts / release notes / support bundles when needed:

- `out/m24_validate/validation_report.json`
- `out/m24_validate/pto_report.json`
- `out/m24_validate/tiff_report.json`
