# Metadata + 360 export

App version: 0.1.0

Panobella can embed basic metadata for exported panoramas:

- GPS (lat/lon/alt)
- Heading/pitch/roll

## CLI: edit metadata

```bash
panobella-cli metadata --project project.json --lat-deg 37.0 --lon-deg -122.0 --heading-deg 90
```

## 360 utilities

Typical uses:

- extract a cube face for edits
- reconstruct an equirectangular pano from cube faces

See `docs/output_formats.md` for output details.
