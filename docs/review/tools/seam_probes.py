#!/usr/bin/env python3
"""Synthetic black-box seam/blend probes for any panorama stitcher.

Renders exact rotation-only (or, for the parallax probe, slightly
translated) pinhole frames of an analytic scene: a textured room (box
walls with brick/window lines and multi-octave noise) plus optional near
poles. The scene is evaluated per ray (2x2 supersampled), so frames are
exact cut-outs of the scene sphere with known focal length and no lens
distortion -- equivalent to cutting them from an infinitely sharp
equirectangular master, without its resampling blur.

Frames are written as 16-bit RGB TIFFs carrying EXIF (focal length, 35 mm
equivalent, focal-plane resolution = 36x24 mm sensor, exposure time,
f-number, ISO), so Lightroom, PTGui, Hugin and AuraStitch all accept them.

Probe sets (each a folder of NFRAMES frames):
  control    plain scene, equal exposure
  A_luma     the same stripes as luma (+-a_amp on R,G,B): lets the luma-only
             seam_metric measure a blend profile with known ground truth
  A_blend    frame 1 carries a faint luma-neutral chroma (R-G) stripe
             pattern in horizontal bands of different wavelengths; per-image
             gains cannot remove it, so its surviving amplitude across the
             overlaps is that frame's blend weight per frequency
  B_route    frame 1 carries opaque single-frame objects at several
             positions inside its left and right overlaps
  C_parallax near poles at 1.6 m, camera centres moved 6 cm per frame
  C0_noparallax  same poles, camera centres fixed (control for C)
  D_exposure frames at +1 / 0 / -1 EV (EXIF exposure time follows)
  D_vignette frame 1 has a strong radial falloff (-1.3 EV at the corners)

The measurement side (`analyze`) differences a probe output against the
control output of the SAME stitcher (registration of frame 1 into the
output comes from seam_metric's registration), and reports:
  A: per-wavelength weight profile of frame 1 across each overlap and its
     10-90 width in source px;
  B: per object: visible fraction / mean opacity -> kept / dropped / cut /
     ghosted;
  D: low-pass luma step across the seams vs the control.
Probe C is scored with seam_metric.py itself (doubling / ghost / breaks).

Usage:
  seam_probes.py generate --out DIR [--width 3000 --height 2000 --hfov 60
                          --frames 3 --overlap 0.35]
  seam_probes.py analyze --probe A_blend --frames DIR/A_blend \
        --output probe.tif --control control.tif --json out.json
"""
import argparse
import json
import math
import struct
import sys
from pathlib import Path

import cv2
import numpy as np

# ------------------------------------------------------------------ scene

ROOM = 8.0  # half size of the box room (m), camera at origin, y up


def hash2(ix, iy, seed):
    h = (ix * 374761393 + iy * 668265263 + seed * 2147483647) & 0xFFFFFFFF
    h = ((h ^ (h >> 13)) * 1274126177) & 0xFFFFFFFF
    return ((h ^ (h >> 16)) & 0xFFFF) / 65535.0


def value_noise(u, v, scale, seed):
    x, y = u / scale, v / scale
    ix, iy = np.floor(x).astype(np.int64), np.floor(y).astype(np.int64)
    fx, fy = x - ix, y - iy
    fx = fx * fx * (3 - 2 * fx)
    fy = fy * fy * (3 - 2 * fy)
    a = hash2(ix, iy, seed)
    b = hash2(ix + 1, iy, seed)
    c = hash2(ix, iy + 1, seed)
    d = hash2(ix + 1, iy + 1, seed)
    return a + (b - a) * fx + (c - a) * fy + (a - b - c + d) * fx * fy


def fbm(u, v, seed, base=1.6, octaves=7):
    s, amp, tot = base, 1.0, 0.0
    out = np.zeros_like(u)
    for o in range(octaves):
        out += amp * value_noise(u, v, s, seed + o)
        tot += amp
        s *= 0.5
        amp *= 0.6
    return out / tot


def line_mask(t, period, width):
    """1 near multiples of period (antialiased by supersampling)."""
    f = np.abs(((t / period) + 0.5) % 1.0 - 0.5) * period
    return (f < width / 2).astype(np.float32)


def cell_rects(u, v, cell, seed, prob):
    """Non-periodic rectangles: one optional rectangle per jittered cell."""
    iu, iv = np.floor(u / cell).astype(np.int64), np.floor(v / cell).astype(np.int64)
    fu, fv = u / cell - iu, v / cell - iv
    on = hash2(iu, iv, seed) < prob
    x0 = 0.05 + 0.4 * hash2(iu, iv, seed + 1)
    y0 = 0.05 + 0.4 * hash2(iu, iv, seed + 2)
    x1 = x0 + 0.2 + 0.35 * hash2(iu, iv, seed + 3)
    y1 = y0 + 0.2 + 0.35 * hash2(iu, iv, seed + 4)
    inside = on & (fu > x0) & (fu < x1) & (fv > y0) & (fv < y1)
    fw = 0.025
    frame = on & (fu > x0 - fw) & (fu < x1 + fw) & (fv > y0 - fw) & (fv < y1 + fw) & ~inside
    tone = hash2(iu, iv, seed + 5)
    return inside, frame, tone


def wall_texture(u, v, wall):
    """Linear RGB albedo of a wall at plane coords (u, v) in metres.

    Deliberately non-periodic (hash-jittered cells, irregular lines,
    multi-octave noise down to ~5 mm) so feature matchers cannot lock onto
    a wrong period.
    """
    seed = 11 * (wall + 1)
    n1 = fbm(u, v, seed, base=2.0, octaves=9)
    n2 = fbm(u + 17.3, v - 4.1, seed + 50, base=0.7, octaves=7)
    hue_a = np.array([[0.62, 0.48, 0.36], [0.42, 0.47, 0.55], [0.55, 0.52, 0.40],
                      [0.50, 0.40, 0.42], [0.38, 0.44, 0.38], [0.62, 0.60, 0.57]])[wall % 6]
    hue_b = hue_a[::-1] * 0.8
    mixw = np.clip((n2 - 0.45) * 6, 0, 1)[..., None]
    base = (0.12 + 0.8 * n1)[..., None] * (hue_a * (1 - mixw) + hue_b * mixw)
    # stone texture: crisp dark speckles at several scales
    sp = (value_noise(u, v, 0.03, seed + 7) > 0.78) | (value_noise(u, v, 0.011, seed + 8) > 0.85)
    col = base * (1 - 0.45 * sp[..., None])
    # irregular cornices: a few long horizontal lines and vertical edges
    for k in range(4):
        hv = 0.5 + 6.0 * hash2(np.int64(k), np.int64(wall), 333)
        col = np.where((np.abs(v - (hv - 3.0)) < 0.02)[..., None], 0.9 * hue_a, col)
        hu = -6.0 + 12.0 * hash2(np.int64(k), np.int64(wall), 444)
        col = np.where((np.abs(u - hu) < 0.025)[..., None], 0.08, col)
    # random windows / panels / signs of varying size
    for cell, sd, pr in ((1.7, 1, 0.55), (0.6, 2, 0.35)):
        inside, frame, tone = cell_rects(u + 0.37 * sd, v - 0.21 * sd, cell, seed + 100 * sd, pr)
        fill = np.stack([0.05 + 0.85 * tone, 0.05 + 0.6 * (1 - tone), 0.1 + 0.5 * hash2(
            np.floor(u / cell).astype(np.int64), np.floor(v / cell).astype(np.int64), seed + 9)], -1)
        fill = fill * (0.6 + 0.4 * n2[..., None])
        col = np.where(inside[..., None], fill, col)
        col = np.where(frame[..., None], 0.88 if sd == 1 else 0.06, col)
    return np.clip(col, 0, 1).astype(np.float32)


def shade_room(o, d):
    """Intersect rays (origin o (3,), dirs d (...,3)) with the box room."""
    t_best = np.full(d.shape[:-1], np.inf, np.float32)
    col = np.zeros(d.shape, np.float32)
    for axis in range(3):
        for sgn in (-1, 1):
            wall = axis * 2 + (sgn > 0)
            with np.errstate(divide='ignore', invalid='ignore'):
                t = (sgn * ROOM - o[axis]) / d[..., axis]
            ok = (t > 0) & (t < t_best)
            if not ok.any():
                continue
            p = o + d[ok] * t[ok][..., None]
            ax = [a for a in range(3) if a != axis]
            u, v = p[:, ax[0]], p[:, ax[1]]
            if axis == 1:  # floor / ceiling
                c = wall_texture(u * 0.7, v * 0.7, wall) * (0.6 if sgn < 0 else 1.2)
            else:
                c = wall_texture(u, v, wall)
            col[ok] = c
            t_best[ok] = t[ok]
    return col, t_best


POLES = [(-1.9, 1.6), (-1.0, 1.7), (-0.2, 1.6), (0.6, 1.65), (1.5, 1.6), (2.3, 1.7)]  # (x, z) metres


def shade_poles(o, d, col, t_best, radius=0.045):
    for k, (px, pz) in enumerate(POLES):
        # rotate pole positions so they sit in the overlaps of a 3-frame row
        ox, oz = o[0] - px, o[2] - pz
        dx, dz = d[..., 0], d[..., 2]
        a = dx * dx + dz * dz
        b = 2 * (ox * dx + oz * dz)
        c = ox * ox + oz * oz - radius * radius
        disc = b * b - 4 * a * c
        hit = disc > 0
        with np.errstate(invalid='ignore', divide='ignore'):
            t = (-b - np.sqrt(np.maximum(disc, 0))) / (2 * a)
        ok = hit & (t > 0) & (t < t_best)
        if not ok.any():
            continue
        y = o[1] + d[..., 1][ok] * t[ok]
        stripe = (np.floor(y / 0.1) % 2).astype(np.float32)
        base = np.array([0.75, 0.72, 0.2]) if k % 2 else np.array([0.15, 0.2, 0.7])
        cc = base[None, :] * (0.35 + 0.65 * stripe)[:, None]
        col[ok] = cc
        t_best[ok] = t[ok]
    return col, t_best


def render_frame(W, H, f_px, yaw_deg, center=(0.0, 0.0, 0.0), poles=False, ss=2):
    cy, cx = (H - 1) / 2, (W - 1) / 2
    yaw = math.radians(yaw_deg)
    R = np.array([[math.cos(yaw), 0, math.sin(yaw)], [0, 1, 0], [-math.sin(yaw), 0, math.cos(yaw)]])
    out = np.zeros((H, W, 3), np.float32)
    o = np.array(center, np.float64)
    rows = 128
    offs = [(i + 0.5) / ss - 0.5 for i in range(ss)]
    for y0 in range(0, H, rows):
        y1 = min(H, y0 + rows)
        yy, xx = np.mgrid[y0:y1, 0:W].astype(np.float64)
        acc = np.zeros((y1 - y0, W, 3), np.float32)
        for oy in offs:
            for ox in offs:
                dx = (xx + ox - cx) / f_px
                dy = -(yy + oy - cy) / f_px
                d = np.stack([dx, dy, np.ones_like(dx)], -1) @ R.T
                d /= np.linalg.norm(d, axis=-1, keepdims=True)
                col, tb = shade_room(o, d)
                if poles:
                    col, tb = shade_poles(o, d, col, tb)
                acc += col
        out[y0:y1] = acc / (ss * ss)
    return out


# ------------------------------------------------------------------ probe overlays (in frame px)

A_WAVELENGTHS = [4, 8, 16, 32, 64, 128, 256]


def a_bands(H):
    """Row bands (y0, y1, wavelength) for the chroma stripe probe."""
    hs = [max(160, 2 * lam) for lam in A_WAVELENGTHS]
    gap = 16
    total = sum(hs) + gap * (len(hs) - 1)
    y = (H - total) // 2
    out = []
    for lam, h in zip(A_WAVELENGTHS, hs):
        out.append((y, y + h, lam))
        y += h + gap
    return out


def a_pattern(H, W):
    p = np.zeros((H, W), np.float32)
    for y0, y1, lam in a_bands(H):
        yy = np.arange(y0, y1, dtype=np.float32)
        p[y0:y1] = np.sin(2 * np.pi * (yy - y0) / lam)[:, None]
    return p


def apply_chroma(lin, p, amp):
    """Luma-neutral R-G modulation in encoded space (applied after encode)."""
    out = lin.copy()
    out[..., 0] += amp * p
    out[..., 1] -= amp * p * (0.2126 / 0.7152)
    return out


def b_objects(W, H, ov_px):
    """Object centres (x, y) and radius in frame-1 pixels inside both overlaps."""
    r = int(0.035 * H)
    objs = []
    for side in (-1, 1):
        # dense around the middle of the overlap, where a default seam sits
        for k, fr in enumerate((0.1, 0.3, 0.42, 0.5, 0.58, 0.7, 0.9)):
            x = (fr * ov_px) if side < 0 else (W - 1 - fr * ov_px)
            y = int(H * (0.12 + 0.12 * k))
            objs.append({'side': side, 'frac_into_overlap': fr, 'x': float(x), 'y': float(y), 'r': r})
    return objs


def draw_objects(img_enc, objs):
    out = img_enc.copy()
    H, W = out.shape[:2]
    yy, xx = np.mgrid[0:H, 0:W]
    for o in objs:
        m = ((xx - o['x']) ** 2 + (yy - o['y']) ** 2) <= o['r'] ** 2
        # a bright magenta disc with a dark cross: high contrast, unmistakable
        out[m] = (0.95, 0.1, 0.85)
        cross = m & ((np.abs(xx - o['x']) < o['r'] * 0.12) | (np.abs(yy - o['y']) < o['r'] * 0.12))
        out[cross] = (0.05, 0.05, 0.05)
    return out


def vignette(W, H, ev_corner):
    yy, xx = np.mgrid[0:H, 0:W].astype(np.float32)
    r2 = ((xx - (W - 1) / 2) ** 2 + (yy - (H - 1) / 2) ** 2) / (((W - 1) / 2) ** 2 + ((H - 1) / 2) ** 2)
    return (2.0 ** (-ev_corner * r2)).astype(np.float32)


# ------------------------------------------------------------------ io

def linear_to_srgb(x):
    x = np.clip(x, 0, 1)
    return np.where(x <= 0.0031308, 12.92 * x, 1.055 * np.power(x, 1 / 2.4) - 0.055).astype(np.float32)


def srgb_to_linear(x):
    x = np.clip(x, 0, 1)
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)


def write_tiff16(path, rgb_enc, exif):
    """Minimal little-endian baseline TIFF (RGB 16-bit, one strip) + EXIF IFD."""
    H, W = rgb_enc.shape[:2]
    data = np.clip(np.round(rgb_enc * 65535), 0, 65535).astype('<u2').tobytes()
    entries0, entriesE = [], []
    blobs = []  # (tag list, idx) placeholders resolved after layout

    def ascii_(s):
        return s.encode() + b'\0'

    def rat(v):
        num, den = (int(round(v * 10000)), 10000)
        return struct.pack('<II', num, den)

    ifd0 = [
        (256, 4, 1, struct.pack('<I', W)),
        (257, 4, 1, struct.pack('<I', H)),
        (258, 3, 3, struct.pack('<HHH', 16, 16, 16)),
        (259, 3, 1, struct.pack('<H', 1)),
        (262, 3, 1, struct.pack('<H', 2)),
        (271, 2, None, ascii_(exif['make'])),
        (272, 2, None, ascii_(exif['model'])),
        (273, 4, 1, None),  # strip offset (filled later)
        (274, 3, 1, struct.pack('<H', 1)),
        (277, 3, 1, struct.pack('<H', 3)),
        (278, 4, 1, struct.pack('<I', H)),
        (279, 4, 1, struct.pack('<I', len(data))),
        (282, 5, 1, rat(72)),
        (283, 5, 1, rat(72)),
        (284, 3, 1, struct.pack('<H', 1)),
        (296, 3, 1, struct.pack('<H', 2)),
        (306, 2, None, ascii_(exif['datetime'])),
        (339, 3, 3, struct.pack('<HHH', 1, 1, 1)),  # SampleFormat: unsigned int
        (34665, 4, 1, None),  # EXIF IFD offset
    ]
    fpres = exif['width'] / 3.6  # px per cm on a 36 mm wide sensor
    ifdE = [
        (33434, 5, 1, struct.pack('<II', 1, int(round(1 / exif['exposure_time']))) if exif['exposure_time'] < 1
         else rat(exif['exposure_time'])),
        (33437, 5, 1, rat(exif['fnumber'])),
        (34855, 3, 1, struct.pack('<H', exif['iso'])),
        (36867, 2, None, ascii_(exif['datetime'])),
        (37386, 5, 1, rat(exif['focal_mm'])),
        (40961, 3, 1, struct.pack('<H', 1)),  # sRGB
        (41486, 5, 1, rat(fpres)),
        (41487, 5, 1, rat(fpres)),
        (41488, 3, 1, struct.pack('<H', 3)),
        (41989, 3, 1, struct.pack('<H', int(round(exif['focal_mm'])))),
    ]

    def layout(entries, start):
        n = len(entries)
        size = 2 + 12 * n + 4
        extra = b''
        recs = []
        for tag, typ, cnt, val in entries:
            if val is None:
                val = b'\0\0\0\0'
            if cnt is None:
                cnt = len(val)
            if len(val) <= 4:
                recs.append([tag, typ, cnt, val.ljust(4, b'\0'), None])
            else:
                off = start + size + len(extra)
                recs.append([tag, typ, cnt, struct.pack('<I', off), None])
                extra += val + (b'\0' if len(val) % 2 else b'')
        return recs, size, extra

    hdr = 8
    recs0, size0, extra0 = layout(ifd0, hdr)
    exif_off = hdr + size0 + len(extra0)
    recsE, sizeE, extraE = layout(ifdE, exif_off)
    data_off = exif_off + sizeE + len(extraE)
    for r in recs0:
        if r[0] == 273:
            r[3] = struct.pack('<I', data_off)
        if r[0] == 34665:
            r[3] = struct.pack('<I', exif_off)

    def pack(recs):
        b = struct.pack('<H', len(recs))
        for tag, typ, cnt, val, _ in sorted(recs, key=lambda r: r[0]):
            b += struct.pack('<HHI', tag, typ, cnt) + val
        return b + struct.pack('<I', 0)

    with open(path, 'wb') as fh:
        fh.write(b'II*\0' + struct.pack('<I', hdr))
        fh.write(pack(recs0) + extra0)
        fh.write(pack(recsE) + extraE)
        fh.write(data)


# ------------------------------------------------------------------ generate

def generate(args):
    out = Path(args.out)
    W, H, n = args.width, args.height, args.frames
    f_px = (W / 2) / math.tan(math.radians(args.hfov / 2))
    focal_mm = 36.0 * f_px / W
    step = args.hfov * (1 - args.overlap)
    yaws = [(k - (n - 1) / 2) * step for k in range(n)]
    # overlap width in frame px at the image centre row (rotation of step degrees)
    ov_px = int(round(W / 2 - f_px * math.tan(math.radians(step - args.hfov / 2))))
    meta = {'width': W, 'height': H, 'hfov_deg': args.hfov, 'f_px': f_px, 'focal_mm_35': focal_mm,
            'yaws_deg': yaws, 'overlap_frac': args.overlap, 'overlap_px_center_row': ov_px,
            'baseline_m_parallax': 0.06, 'a_amp': args.a_amp, 'a_bands': a_bands(H),
            'b_objects': b_objects(W, H, ov_px), 'room_half_m': ROOM, 'poles_xz_m': POLES, 'sets': {}}
    base_exif = {'make': 'AuraStitchProbe', 'model': 'SynthCam 36x24', 'width': W, 'focal_mm': focal_mm,
                 'fnumber': 8.0, 'iso': 100, 'exposure_time': 1 / 125}

    def frames(name, poles=False, baseline=0.0):
        cache = []
        for k, yaw in enumerate(yaws):
            c = (baseline * (k - (n - 1) / 2), 0.0, 0.0)
            print(f'render {name} frame {k} yaw {yaw:+.1f} centre {c}', flush=True)
            cache.append(render_frame(W, H, f_px, yaw, c, poles=poles, ss=args.ss))
        return cache

    def write(name, encs, exps=None):
        d = out / name
        d.mkdir(parents=True, exist_ok=True)
        files = []
        for k, e in enumerate(encs):
            ex = dict(base_exif)
            ex['datetime'] = f'2026:12:11 12:00:{k:02d}'
            if exps is not None:
                ex['exposure_time'] = exps[k]
            p = d / f'{name}_{k}.tif'
            write_tiff16(p, e, ex)
            files.append(p.name)
        meta['sets'][name] = files

    gain = 1.0
    plain = frames('plain')
    enc = [linear_to_srgb(gain * x) for x in plain]
    write('control', enc)
    # A: chroma stripes on frame 1 only
    mid = n // 2
    pa = a_pattern(H, W)
    encA = list(enc)
    encA[mid] = np.clip(apply_chroma(enc[mid], pa, args.a_amp), 0, 1)
    write('A_blend', encA)
    # A_luma: the same stripes as a luma modulation (cross-checks the
    # luma-based seam_metric, which cannot see the luma-neutral A_blend)
    encL = list(enc)
    encL[mid] = np.clip(enc[mid] + args.a_amp * pa[..., None], 0, 1)
    write('A_luma', encL)
    # B: single-frame objects on frame 1
    encB = list(enc)
    encB[mid] = draw_objects(enc[mid], meta['b_objects'])
    write('B_route', encB)
    # D: exposure +1/0/-1 EV and vignetting
    evs = [1.0 - 2.0 * k / max(1, n - 1) for k in range(n)]
    encD = [linear_to_srgb(gain * (2.0 ** ev) * x * 0.5) for ev, x in zip(evs, plain)]
    write('D_exposure', encD, exps=[(1 / 125) * (2.0 ** ev) for ev in evs])
    meta['d_exposure_ev'] = evs
    encV = list(enc)
    encV[mid] = linear_to_srgb(gain * plain[mid] * vignette(W, H, args.vig_ev)[..., None])
    write('D_vignette', encV)
    meta['d_vignette_corner_ev'] = args.vig_ev
    del plain
    # C: near poles with and without camera-centre motion
    write('C0_noparallax', [linear_to_srgb(gain * x) for x in frames('C0', poles=True)])
    write('C_parallax', [linear_to_srgb(gain * x) for x in frames('C', poles=True, baseline=0.06)])
    (out / 'probes.json').write_text(json.dumps(meta, indent=1))
    print(json.dumps({k: v for k, v in meta.items() if k not in ('b_objects', 'a_bands')}, indent=1))


# ------------------------------------------------------------------ analyze

def load_out(path, ref_shape=None):
    im = cv2.imread(str(path), cv2.IMREAD_UNCHANGED)
    if im is None:
        raise SystemExit(f'cannot read {path}')
    sc = 255.0 if im.dtype == np.uint8 else 65535.0 if im.dtype == np.uint16 else 1.0
    im = im.astype(np.float32) / sc
    alpha = None
    if im.ndim == 3 and im.shape[2] == 4:
        alpha = im[..., 3]
        im = im[..., :3]
    rgb = im[..., ::-1].copy()
    return rgb, alpha


def register_frame(frame_path, output_path, cache):
    """Mapping output px -> frame px via seam_metric's registration."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import seam_metric as sm
    obgr, oa = sm.read_image(output_path, cache, keep_alpha=True)
    O = sm.luma(obgr)
    Ov = (oa > 0.99).astype(np.float32) if oa is not None else np.ones_like(O)
    O_u8 = sm.to_u8(O, Ov)
    o_pts, o_des = sm.sift_features(O_u8, 60000, (Ov > 0).astype(np.uint8))
    src = sm.Source(frame_path, 0)
    if not sm.register_source(src, O_u8, o_pts, o_des, O.shape, cache, print):
        raise SystemExit('frame registration failed')
    sm.warp_source(src)
    return src


def analyze(args):
    meta = json.loads((Path(args.frames).parent / 'probes.json').read_text())
    n = len(meta['yaws_deg'])
    mid = n // 2
    frame = Path(args.frames).parent / 'control' / meta['sets']['control'][mid]
    P, Pa = load_out(args.output)
    C, Ca = load_out(args.control)
    if P.shape != C.shape:
        raise SystemExit(f'probe {P.shape} and control {C.shape} outputs differ in size: '
                         'the stitcher did not reproduce its geometry; cannot difference')
    src = register_frame(frame, args.control, args.cache_dir)
    x0, y0, x1, y1 = src.bbox
    sx, sy, m = src.sx, src.sy, src.mask > 0
    res = {'probe': args.probe, 'output': str(args.output), 'control': str(args.control),
           'frame_scale_src_per_out': src.scale}
    lumaP = 0.2126 * P[..., 0] + 0.7152 * P[..., 1] + 0.0722 * P[..., 2]
    lumaC = 0.2126 * C[..., 0] + 0.7152 * C[..., 1] + 0.0722 * C[..., 2]
    W, H = meta['width'], meta['height']
    if args.probe in ('A_blend', 'A_luma'):
        if args.probe == 'A_blend':
            # chroma difference (R - G*0.2126/0.7152 direction) of probe vs control
            dch = (P[..., 0] - C[..., 0]) - (P[..., 1] - C[..., 1]) * (0.2126 / 0.7152)
            k = 1 + (0.2126 / 0.7152) ** 2
        else:
            dch = lumaP - lumaC
            k = 1.0
        dch = dch[y0:y1, x0:x1]
        bands = []
        for (by0, by1, lam) in meta['a_bands']:
            # rows of the frame band, keep away from band edges by one wavelength/2
            inb = m & (sy >= by0 + lam / 2) & (sy < by1 - lam / 2)
            if inb.sum() < 500:
                continue
            phase = 2 * np.pi * (sy - by0) / lam
            # local demodulation: project the difference on sin/cos of the phase
            # window: two wavelengths along the stripe phase (output y), 3 px
            # across (output x), so the x profile is not smeared
            win = int(max(9, 2 * lam / src.scale)) | 1
            ksz = (3, win)
            s_, c_ = np.sin(phase), np.cos(phase)
            num_s = cv2.boxFilter((dch * s_ * inb).astype(np.float32), -1, ksz, normalize=False)
            num_c = cv2.boxFilter((dch * c_ * inb).astype(np.float32), -1, ksz, normalize=False)
            den = cv2.boxFilter((s_ * s_ * inb).astype(np.float32), -1, ksz, normalize=False)
            amp = np.hypot(num_s, num_c) / np.maximum(den, 1e-6) / (args.amp * k)
            # profiles along frame x in row chunks; each chunk is aligned on its
            # own 50 % crossing per side before aggregation, so a seam that
            # wanders from row to row (content-driven seams) does not smear
            # the measured ramp. The crossing spread is reported separately.
            edges = np.arange(0, W + 1, 4)
            centers = (edges[:-1] + edges[1:]) / 2
            cen = (centers > W * 0.42) & (centers < W * 0.58)
            ch = max(48, 2 * lam)
            widths = {}
            ref_all = []
            for side in ('left', 'right'):
                rows = []
                for cy0 in np.arange(by0 + lam / 2, by1 - lam / 2, ch):
                    sel = inb & (sy >= cy0) & (sy < cy0 + ch)
                    if sel.sum() < 200:
                        continue
                    idx = np.digitize(sx[sel], edges) - 1
                    av = amp[sel]
                    cnt = np.bincount(idx, minlength=len(edges))[:len(edges) - 1]
                    prof = np.full(len(edges) - 1, np.nan)
                    for bb in np.nonzero(cnt > 3)[0]:
                        prof[bb] = np.median(av[idx == bb])
                    ref = np.nanmedian(prof[cen]) if np.isfinite(prof[cen]).any() else np.nan
                    if not np.isfinite(ref) or ref <= 0:
                        continue
                    ref_all.append(ref)
                    pn = prof / ref
                    sd = centers < W / 2 if side == 'left' else centers > W / 2
                    c, v = centers[sd], pn[sd]
                    if side == 'right':
                        c, v = (W - c)[::-1], v[::-1]
                    ok = np.isfinite(v)
                    c, v = c[ok], np.clip(v[ok], 0, 1.2)
                    if c.size < 10:
                        continue
                    k50 = np.nonzero(v >= 0.5)[0]
                    if k50.size == 0:
                        continue
                    rows.append((c, v, float(c[k50[0]])))
                if not rows:
                    widths[side] = None
                    continue
                d50s = np.array([r[2] for r in rows])
                d50m = float(np.median(d50s))
                rel = np.arange(-W / 2, W / 2 + 1, 4.0)
                stack = np.full((len(rows), rel.size), np.nan)
                for i_, (c, v, d50) in enumerate(rows):
                    stack[i_] = np.interp(rel, c - d50, v, left=np.nan, right=np.nan)
                with np.errstate(all='ignore'):
                    agg = np.nanmedian(stack, 0)
                ok = np.isfinite(agg)
                rc, av_ = rel[ok], agg[ok]

                def cross(level, rc=rc, av_=av_):
                    # walk outward from the 50 % point in both directions
                    i0 = np.argmin(np.abs(rc))
                    if level < 0.5:
                        k_ = np.nonzero(av_[:i0 + 1][::-1] <= level)[0]
                        return float(rc[i0 - k_[0]]) if k_.size else float('nan')
                    k_ = np.nonzero(av_[i0:] >= level)[0]
                    return float(rc[i0 + k_[0]]) if k_.size else float('nan')
                w10, w90 = cross(0.1), cross(0.9)
                widths[side] = {'d50_px_from_edge': d50m, 'd50_spread_px': float(np.quantile(d50s, 0.9) - np.quantile(d50s, 0.1)),
                                'n_chunks': len(rows), 'd10_rel_px': w10, 'd90_rel_px': w90,
                                'width_10_90_px': w90 - w10,
                                'profile_rel': rc[np.abs(rc) <= 600].tolist()[::2],
                                'profile_w': np.round(av_[np.abs(rc) <= 600], 3).tolist()[::2]}
            ref = float(np.median(ref_all)) if ref_all else float('nan')
            bands.append({'wavelength_px': lam, 'ref_amp': ref if np.isfinite(ref) else None,
                          'widths': widths})
        res['bands'] = bands
    elif args.probe == 'B_route':
        dd = np.abs(P - C).sum(-1)[y0:y1, x0:x1]
        objs = []
        for o in meta['b_objects']:
            inside = m & (((sx - o['x']) ** 2 + (sy - o['y']) ** 2) <= (o['r'] * 0.85) ** 2)
            if inside.sum() < 20:
                objs.append({**o, 'status': 'outside-canvas'})
                continue
            # expected difference: object colour vs control colour at full opacity
            exp_ = np.abs(np.array([0.95, 0.1, 0.85])[None] - C[y0:y1, x0:x1][inside]).sum(-1)
            got = dd[inside]
            op = got / np.maximum(exp_, 1e-3)
            vis = float(np.mean(op > 0.5))
            mean_op = float(np.median(op))
            status = ('kept' if vis > 0.9 and mean_op > 0.8 else 'dropped' if vis < 0.05 and mean_op < 0.1 else
                      'ghosted' if vis < 0.9 and 0.2 < mean_op < 0.8 and np.std(op) < 0.25 else 'cut')
            objs.append({**o, 'visible_frac': vis, 'median_opacity': mean_op, 'opacity_std': float(np.std(op)),
                         'status': status})
        res['objects'] = objs
    elif args.probe in ('D_exposure', 'D_vignette'):
        # low-pass luma ratio probe/control across frame 1's footprint, profile along frame x
        lp = lambda x: cv2.GaussianBlur(srgb_to_linear(x).astype(np.float32), (0, 0), 6)
        r = np.log2(lp(lumaP)[y0:y1, x0:x1] + 1e-4) - np.log2(lp(lumaC)[y0:y1, x0:x1] + 1e-4)
        mid_rows = m & (sy > H * 0.3) & (sy < H * 0.7)
        xs, rv = sx[mid_rows], r[mid_rows]
        edges = np.arange(-W * 0.5, W * 1.5 + 1, 8)
        idx = np.digitize(xs, edges) - 1
        cen, val = [], []
        for b in range(len(edges) - 1):
            sel = idx == b
            if sel.sum() > 10:
                cen.append(float((edges[b] + edges[b + 1]) / 2))
                val.append(float(np.median(rv[sel])))
        cen, val = np.array(cen), np.array(val)
        val = val - np.median(val[(cen > W * 0.4) & (cen < W * 0.6)])
        grad = np.abs(np.diff(val)) / 8.0
        res['profile_x'] = cen.tolist()
        res['ratio_ev'] = np.round(val, 4).tolist()
        res['max_gradient_ev_per_100px'] = float(grad.max() * 100) if grad.size else None
        res['range_ev'] = float(val.max() - val.min()) if val.size else None
        res['note'] = 'profile only covers frame-1 footprint (x in frame px); seams sit near the overlaps'
    else:
        raise SystemExit('probe C is scored with seam_metric.py')
    if args.json:
        Path(args.json).parent.mkdir(parents=True, exist_ok=True)
        Path(args.json).write_text(json.dumps(res, indent=1))
    short = {k: v for k, v in res.items() if k not in ('profile_x', 'ratio_ev')}
    if 'bands' in short:
        def fmt(w):
            if not w:
                return '   (none)'
            return 'seam@%5.0f wander %4.0f  w10-90 %5.0f (%+5.0f..%+5.0f)' % (
                w['d50_px_from_edge'], w['d50_spread_px'], w['width_10_90_px'], w['d10_rel_px'], w['d90_rel_px'])
        short['bands'] = ['lam %4d  L: %s | R: %s' % (b['wavelength_px'], fmt(b['widths']['left']), fmt(b['widths']['right']))
                          for b in short['bands']]
    print(json.dumps(short, indent=1))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    g = sub.add_parser('generate')
    g.add_argument('--out', required=True)
    g.add_argument('--width', type=int, default=3000)
    g.add_argument('--height', type=int, default=2000)
    g.add_argument('--hfov', type=float, default=60.0)
    g.add_argument('--frames', type=int, default=3)
    g.add_argument('--overlap', type=float, default=0.35)
    g.add_argument('--ss', type=int, default=2, help='supersampling per axis')
    g.add_argument('--a-amp', type=float, default=0.03, help='chroma stripe amplitude (encoded units)')
    g.add_argument('--vig-ev', type=float, default=1.3)
    a = sub.add_parser('analyze')
    a.add_argument('--probe', required=True, choices=['A_blend', 'A_luma', 'B_route', 'D_exposure', 'D_vignette'])
    a.add_argument('--frames', required=True, help='probe set folder (sibling of probes.json)')
    a.add_argument('--output', required=True)
    a.add_argument('--control', required=True)
    a.add_argument('--amp', type=float, default=0.03)
    a.add_argument('--json')
    a.add_argument('--cache-dir', default=str(Path.home() / '.cache' / 'seam_metric'))
    args = ap.parse_args()
    generate(args) if args.cmd == 'generate' else analyze(args)


if __name__ == '__main__':
    sys.exit(main())
