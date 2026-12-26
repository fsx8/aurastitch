#!/usr/bin/env python3

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import List, Tuple


@dataclass(frozen=True)
class Img:
    w: int
    h: int
    rgb: Tuple[int, int, int]


def ppm_p3(img: List[List[Tuple[int, int, int]]]) -> str:
    h = len(img)
    w = len(img[0]) if h else 0
    lines = ["P3", f"{w} {h}", "255"]
    for row in img:
        lines.append(" ".join(f"{r} {g} {b}" for (r, g, b) in row))
    lines.append("")
    return "\n".join(lines)


def solid(w: int, h: int, rgb: Tuple[int, int, int]) -> List[List[Tuple[int, int, int]]]:
    return [[rgb for _ in range(w)] for _ in range(h)]


def stitch_mock(images: List[Img], overlap_frac: float = 0.2) -> List[List[Tuple[int, int, int]]]:
    # Mirrors `aurastitch-core/src/stitcher_mock.rs`.
    if len(images) < 2:
        raise ValueError("need >= 2 images")

    out_h = max(im.h for im in images)

    segments: List[Tuple[int, int, int, Img]] = []
    cursor_x = 0
    for idx, im in enumerate(images):
        overlap = 0 if idx == 0 else round(im.w * overlap_frac)
        start_x = cursor_x - overlap
        segments.append((start_x, im.w, overlap, im))
        cursor_x = start_x + im.w

    out_w = max(cursor_x, 1)
    out = solid(out_w, out_h, (0, 0, 0))

    for (start_x, w, overlap, im) in segments:
        src = solid(im.w, im.h, im.rgb)
        for y in range(im.h):
            for x in range(w):
                out_x = start_x + x
                px = src[y][x]
                if overlap > 0 and x < overlap:
                    alpha = x / overlap
                    dr, dg, db = out[y][out_x]
                    pr, pg, pb = px
                    out[y][out_x] = (
                        int(dr * (1 - alpha) + pr * alpha),
                        int(dg * (1 - alpha) + pg * alpha),
                        int(db * (1 - alpha) + pb * alpha),
                    )
                else:
                    out[y][out_x] = px

    return out


def write_dataset(root: Path, name: str, imgs: List[Img]) -> None:
    ds_dir = root / "datasets" / name
    bl_dir = root / "baseline" / name
    ds_dir.mkdir(parents=True, exist_ok=True)
    bl_dir.mkdir(parents=True, exist_ok=True)

    for idx, img in enumerate(imgs, start=1):
        ppm = ppm_p3(solid(img.w, img.h, img.rgb))
        (ds_dir / f"{idx:02}.ppm").write_text(ppm, encoding="utf-8")

    pano = stitch_mock(imgs)
    (bl_dir / "panorama.ppm").write_text(ppm_p3(pano), encoding="utf-8")


def main() -> None:
    root = Path(__file__).resolve().parents[1]
    w, h = 10, 5

    write_dataset(
        root,
        "indoor-5",
        [Img(w, h, (255, 0, 0)), Img(w, h, (0, 255, 0)), Img(w, h, (0, 0, 255))],
    )
    write_dataset(
        root,
        "outdoor-5",
        [Img(w, h, (255, 255, 0)), Img(w, h, (0, 255, 255)), Img(w, h, (255, 0, 255))],
    )
    write_dataset(
        root,
        "low-texture",
        [Img(w, h, (60, 60, 60)), Img(w, h, (120, 120, 120)), Img(w, h, (180, 180, 180))],
    )


if __name__ == "__main__":
    main()

