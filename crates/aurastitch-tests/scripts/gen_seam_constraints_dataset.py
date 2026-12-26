#!/usr/bin/env python3
"""Generate the `seam-constraints-2` golden dataset (SEAM_EDITING E3).

The fixture reuses the proven rig-preview-2x2 synthetic inputs + control
points (byte-identical copies) so the alignment behavior is already gated
elsewhere, and layers on:
  - photometric.seam = "on" with the optimum (graphcut) seam mode, and
  - a committed constraint sidecar pinning a vertical band of the output
    canvas to image 2 (pin code 3), content-addressed like the backend's
    `write_seam_constraint_asset_png` (R = low byte, G = high byte).

Deterministic: pure stdlib, fixed pin geometry, hash computed over the exact
canonical bytes (LE u32 width, LE u32 height, LE u16 pins).

Usage: python3 gen_seam_constraints_dataset.py <repo-root>
"""

import hashlib
import json
import os
import shutil
import struct
import sys
import zlib

NAME = "seam-constraints-2"
CANVAS_W, CANVAS_H = 128, 64
PIN_LABEL = 2  # image index 2 (i1_s0 in the rig fixture)
PIN_CODE = PIN_LABEL + 1
BAND_X0, BAND_X1 = 56, 72  # [x0, x1) vertical band, full height


def constraint_png(w: int, h: int, pins: list[int]) -> bytes:
    """RGB PNG with R = low byte / G = high byte of each pin value."""
    rows = b""
    for y in range(h):
        row = b"\x00"  # filter: none
        for x in range(w):
            v = pins[y * w + x]
            row += bytes([v & 0xFF, (v >> 8) & 0xFF, 0])
        rows += row
    def chunk(kind: bytes, payload: bytes) -> bytes:
        c = struct.pack(">I", len(payload)) + kind + payload
        return c + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


def constraint_hash(w: int, h: int, pins: list[int]) -> str:
    hasher = hashlib.sha256()
    hasher.update(struct.pack("<I", w))
    hasher.update(struct.pack("<I", h))
    for v in pins:
        hasher.update(struct.pack("<H", v))
    return hasher.hexdigest()


def main(repo_root: str) -> None:
    src = os.path.join(repo_root, "crates", "aurastitch-tests", "datasets", "rig-preview-2x2")
    dst = os.path.join(repo_root, "crates", "aurastitch-tests", "datasets", NAME)
    os.makedirs(os.path.join(dst, "assets"), exist_ok=True)

    for ppm in ("i0_s0.ppm", "i0_s1.ppm", "i1_s0.ppm", "i1_s1.ppm"):
        shutil.copyfile(os.path.join(src, ppm), os.path.join(dst, ppm))

    with open(os.path.join(src, "project.json")) as f:
        project = json.load(f)
    project["photometric"]["seam"] = "on"
    project["photometric"]["seam_mode"] = "graphcut"

    pins = [0] * (CANVAS_W * CANVAS_H)
    for y in range(CANVAS_H):
        for x in range(BAND_X0, BAND_X1):
            pins[y * CANVAS_W + x] = PIN_CODE
    digest = constraint_hash(CANVAS_W, CANVAS_H, pins)
    filename = f"seam_constraints_{CANVAS_W}x{CANVAS_H}_{digest}.png"
    with open(os.path.join(dst, "assets", filename), "wb") as f:
        f.write(constraint_png(CANVAS_W, CANVAS_H, pins))
    project["seam_constraints"] = {
        "canvas_width": CANVAS_W,
        "canvas_height": CANVAS_H,
        "layer": {
            "path": f"assets/{filename}",
            "content_hash": digest,
            "width": CANVAS_W,
            "height": CANVAS_H,
        },
    }
    with open(os.path.join(dst, "project.json"), "w") as f:
        json.dump(project, f, indent=2)
        f.write("\n")

    with open(os.path.join(dst, "seam_constraints.json"), "w") as f:
        json.dump(
            {
                "version": 1,
                "pin_label": PIN_LABEL,
                "pin_code": PIN_CODE,
                "band_x": [BAND_X0, BAND_X1],
                "note": (
                    "SEAM_EDITING E3 gate: preview must be baseline-stable and "
                    "every pin must be respected in the solved seam map."
                ),
            },
            f,
        )
        f.write("\n")

    with open(os.path.join(dst, "README.md"), "w") as f:
        f.write(
            f"""# {NAME}

Golden dataset for painted hard seam constraints through the render path (ADR-0032).

## Fixture

- Inputs + control points + rig: byte-identical copies of the proven
  `rig-preview-2x2` synthetic fixture (its own gate covers the alignment).
- `photometric.seam = "on"`, `seam_mode = "graphcut"` (the optimum finder —
  the only mode that honors constraints).
- `assets/{filename}`: constraint sidecar pinning the vertical band
  x in [{BAND_X0}, {BAND_X1}) of the {CANVAS_W}x{CANVAS_H} base canvas to
  image index {PIN_LABEL} (pin code {PIN_CODE}: value = label + 1, 0 = free).

## Gate

`seam_constraints.json` marks the dataset for the `SeamConstraints` pipeline:

1. Render stability: the preview matches
   `baseline/seam_constraints/{NAME}/panorama.png` by SSIM (pixels change
   when a user constrains — the dataset exists to pin that change down).
2. Pin respect: every non-zero pin maps to a seam label equal to
   `pin - 1` in the solved `SeamMap` through the render path.
3. Alignment metrics match `baseline/seam_constraints/{NAME}/metrics.json`
   (constraint edits must never disturb the camera solution).

## Refresh baselines

    cargo run -p aurastitch-tests -- --dataset {NAME} --update-baseline
"""
        )
    print(f"wrote {dst}")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: gen_seam_constraints_dataset.py <repo-root>")
    main(sys.argv[1])
