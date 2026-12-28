#!/usr/bin/env python3

from __future__ import annotations

import json
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
DATASETS = ROOT / "datasets"


def write_ppm_p3(path: Path, w: int, h: int, pixels: list[tuple[int, int, int]]):
    assert len(pixels) == w * h
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="ascii", newline="\n") as f:
        f.write("P3\n")
        f.write(f"{w} {h}\n")
        f.write("255\n")
        # One pixel per line for stable diffs.
        for r, g, b in pixels:
            f.write(f"{r} {g} {b}\n")


def camera_identity(focal: float):
    return {
        "rotation": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "focal_length_px": focal,
    }


def write_final_quality_json(path: Path, final_w: int, final_h: int):
    cfg = {
        "final_width": final_w,
        "final_height": final_h,
        "projection": "spherical",
        "cameras": [camera_identity(5.0), camera_identity(5.0)],
        "masks": {},
        "mask_behavior": "seam_only",
        "exposure_comp": "off",
        "exposure_mode": "scalar",
        "seam": "on",
        "blend": "feather",
        "tile_size": 32,
        "smart_mask_eval": {
            "deghost": {
                "enabled": True,
                "ghost_res": 0.5,
                "smooth_radius": 0,
                "min_views": 2,
                "threshold": 0.05,
                "bias_weight": 1.0,
                "mode": "Soft",
                "dev_max": 0.35,
                "texture_grad_min": 0.0,
            },
            "suggest_ghost_threshold": 0.0,
            "suggest_dev_ratio": 0.1,
            "require_improvement": True,
            "require_nonempty": True,
        },
    }
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")


def gen_moving_subjects(name: str):
    w, h = 16, 8
    base = (10, 10, 10)
    bright = (250, 250, 250)
    # Image 0: flat
    p0 = [base for _ in range(w * h)]
    # Image 1: moving bright block
    p1 = [base for _ in range(w * h)]
    for y in range(2, 6):
        for x in range(5, 11):
            p1[y * w + x] = bright

    d = DATASETS / name
    write_ppm_p3(d / "01.ppm", w, h, p0)
    write_ppm_p3(d / "02.ppm", w, h, p1)
    write_final_quality_json(d / "final_quality.json", 32, 16)


def gen_foliage_like_texture(name: str):
    w, h = 16, 8
    low = (50, 80, 50)
    high = (200, 220, 200)

    # Image 0: vertical stripes (high texture in median).
    p0 = []
    for y in range(h):
        for x in range(w):
            p0.append(low if (x % 2 == 0) else high)

    # Image 1: same stripes, but invert stripe phase in a region.
    p1 = list(p0)
    for y in range(1, 7):
        for x in range(4, 12):
            p1[y * w + x] = high if (p0[y * w + x] == low) else low

    d = DATASETS / name
    write_ppm_p3(d / "01.ppm", w, h, p0)
    write_ppm_p3(d / "02.ppm", w, h, p1)
    write_final_quality_json(d / "final_quality.json", 32, 16)


def gen_thin_overlap(name: str):
    w, h = 16, 8
    base = (30, 30, 30)
    bright = (250, 250, 250)

    p0 = [base for _ in range(w * h)]
    p1 = [base for _ in range(w * h)]
    for y in range(h):
        p0[y * w + 8] = bright
        p1[y * w + 9] = bright

    d = DATASETS / name
    write_ppm_p3(d / "01.ppm", w, h, p0)
    write_ppm_p3(d / "02.ppm", w, h, p1)
    write_final_quality_json(d / "final_quality.json", 32, 16)


def main():
    gen_moving_subjects("final-quality-smartmask-moving")
    gen_foliage_like_texture("final-quality-smartmask-foliage")
    gen_thin_overlap("final-quality-smartmask-thin-overlap")
    print("Generated smartmask datasets")


if __name__ == "__main__":
    main()
