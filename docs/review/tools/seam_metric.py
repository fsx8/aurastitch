#!/usr/bin/env python3
"""Reference-free seam-quality metric for any stitcher's panorama.

Inputs: the source frames and one stitched output (any stitcher, any
projection). No reference render is needed. The tool:

1. registers every source into the output: SIFT matches -> robust
   homography -> smooth polynomial correction (handles cylindrical and
   lens-corrected outputs), then a dense DIS-flow refinement whose
   correspondences are taken only where the source alone explains the
   output, so a stitcher's own misalignment is never "registered away";
2. fits per-source tone (monotone curve + radial falloff) so sources and
   output are comparable;
3. infers per-pixel ownership (which source the output shows) and the
   seams between owners;
4. per overlapping pair and per frequency band, fits the output as
   alpha*A + (1-alpha)*B in sliding windows and reads the alpha ramp
   across the seam (blend width per band);
5. scores: doubling (output matches no single source), ghost (output
   matches no blend of the sources), seam disparity (how far the two
   sources disagree along the seam path), line continuity (lateral break
   and kink of output line segments crossing a seam) and the low-pass
   exposure step across seams.

Every length is reported in SOURCE pixels so stitchers whose canvases have
different scales compare directly. Scores are only comparable between
outputs of the SAME capture set.

Dependencies: numpy, opencv (cv2 with SIFT, DIS flow, LSD). RAW sources
(.dng etc.) are decoded with macOS `sips` into --cache-dir.

Usage:
  seam_metric.py --output pano.tif --sources a.jpg b.jpg ... --json out.json
                 [--max-dim 6000] [--debug-dir dir] [--cache-dir dir]
"""
import argparse
import hashlib
import json
import math
import subprocess
import sys
import time
from pathlib import Path

import cv2
import numpy as np

RAW_EXT = {'.dng', '.cr2', '.cr3', '.nef', '.arw', '.raf', '.orf', '.rw2', '.pef', '.srw'}
EPS = 1e-6


# ---------------------------------------------------------------- image io

def read_image(path, cache_dir, keep_alpha=False):
    """Return (bgr float32 in [0,1], alpha float32 or None)."""
    p = Path(path)
    if p.suffix.lower() in RAW_EXT:
        st = p.stat()
        key = hashlib.sha1(f'{p.resolve()}|{st.st_size}|{st.st_mtime_ns}'.encode()).hexdigest()[:16]
        out = Path(cache_dir) / f'{p.stem}-{key}.tif'
        if not out.exists():
            out.parent.mkdir(parents=True, exist_ok=True)
            subprocess.run(['sips', '-s', 'format', 'tiff', str(p), '--out', str(out)],
                           check=True, capture_output=True)
        p = out
    if keep_alpha:
        im = cv2.imread(str(p), cv2.IMREAD_UNCHANGED)
    else:
        im = cv2.imread(str(p), cv2.IMREAD_COLOR | cv2.IMREAD_ANYDEPTH)
    if im is None:
        raise SystemExit(f'cannot read {path}')
    if im.dtype == np.uint8:
        scale = 255.0
    elif im.dtype == np.uint16:
        scale = 65535.0
    else:
        scale = 1.0
    im = im.astype(np.float32) / scale
    alpha = None
    if im.ndim == 2:
        im = cv2.cvtColor(im, cv2.COLOR_GRAY2BGR)
    elif im.shape[2] == 4:
        alpha = im[:, :, 3].copy()
        im = im[:, :, :3]
    return np.ascontiguousarray(im), alpha


def luma(bgr):
    return (0.0722 * bgr[:, :, 0] + 0.7152 * bgr[:, :, 1] + 0.2126 * bgr[:, :, 2]).astype(np.float32)


def srgb_to_linear(x):
    x = np.clip(x, 0.0, 1.0)
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)


def to_u8(gray, mask=None, clahe=True):
    v = gray[mask > 0] if mask is not None and np.any(mask > 0) else gray
    lo, hi = np.percentile(v, [0.5, 99.5]) if v.size else (0.0, 1.0)
    u = np.clip((gray - lo) / max(hi - lo, 1e-4) * 255.0, 0, 255).astype(np.uint8)
    if clahe:
        u = cv2.createCLAHE(clipLimit=2.0, tileGridSize=(8, 8)).apply(u)
    return u


# ---------------------------------------------------------------- filters

def gblur(x, s):
    if s <= 0:
        return x
    if s <= 8:
        return cv2.GaussianBlur(x, (0, 0), s, borderType=cv2.BORDER_REFLECT)
    h, w = x.shape[:2]
    f = s / 4.0
    sw, sh = max(1, int(round(w / f))), max(1, int(round(h / f)))
    small = cv2.resize(x, (sw, sh), interpolation=cv2.INTER_AREA)
    small = cv2.GaussianBlur(small, (0, 0), 4.0, borderType=cv2.BORDER_REFLECT)
    return cv2.resize(small, (w, h), interpolation=cv2.INTER_LINEAR)


def blur_nc(x, m, s):
    """Normalized-convolution blur: masked pixels are filled from valid ones."""
    if s <= 0:
        return x, m.astype(np.float32)
    num = gblur(x * m, s)
    den = gblur(m.astype(np.float32), s)
    return num / np.maximum(den, EPS), den


def box(x, w):
    return cv2.boxFilter(x, -1, (w, w), normalize=True, borderType=cv2.BORDER_REFLECT)


def odd(n):
    n = int(round(n))
    return n if n % 2 else n + 1


def band_stack(img, mask, sigmas):
    """Difference-of-Gaussian bands: band k = G(s_k) - G(s_{k+1}), s_0 = 0.

    Returns (bands, support) where support[k] is the normalized-convolution
    density at s_{k+1} (1.0 = fully inside the mask).
    """
    levels, dens = [], []
    for s in sigmas:
        g, d = blur_nc(img, mask, s)
        levels.append(g)
        dens.append(d)
    bands = [levels[k] - levels[k + 1] for k in range(len(sigmas) - 1)]
    support = [np.minimum(dens[k + 1], mask) for k in range(len(sigmas) - 1)]
    return bands, support


# ---------------------------------------------------------------- geometry

def poly_terms(xn, yn, deg):
    cols = []
    for i in range(deg + 1):
        for j in range(deg + 1 - i):
            cols.append((xn ** i) * (yn ** j))
    return np.stack(cols, axis=-1)


class Mapping:
    """Output (analysis px) -> source (full-res px): homography + polynomial."""

    def __init__(self, H, center, half, deg=0, cx=None, cy=None):
        self.H = H
        self.center = center
        self.half = half
        self.deg = deg
        self.cx = cx
        self.cy = cy

    def base(self, ox, oy):
        H = self.H
        w = H[2, 0] * ox + H[2, 1] * oy + H[2, 2]
        sx = (H[0, 0] * ox + H[0, 1] * oy + H[0, 2]) / w
        sy = (H[1, 0] * ox + H[1, 1] * oy + H[1, 2]) / w
        return sx, sy

    def __call__(self, ox, oy):
        sx, sy = self.base(ox, oy)
        if self.cx is not None:
            T = poly_terms((ox - self.center[0]) / self.half, (oy - self.center[1]) / self.half, self.deg)
            sx = sx + T @ self.cx
            sy = sy + T @ self.cy
        return sx, sy

    def fit_poly(self, o, s, wts, deg):
        sx, sy = self.base(o[:, 0], o[:, 1])
        T = poly_terms((o[:, 0] - self.center[0]) / self.half, (o[:, 1] - self.center[1]) / self.half, deg)
        sw = np.sqrt(wts)[:, None]
        lam = 1e-6 * np.eye(T.shape[1])
        A = (T * sw).T @ (T * sw) + lam
        self.cx = np.linalg.solve(A, (T * sw).T @ ((s[:, 0] - sx) * sw[:, 0]))
        self.cy = np.linalg.solve(A, (T * sw).T @ ((s[:, 1] - sy) * sw[:, 0]))
        self.deg = deg

    def residual(self, o, s):
        px, py = self(o[:, 0], o[:, 1])
        return np.hypot(px - s[:, 0], py - s[:, 1])


def sift_features(u8, nfeatures, mask=None):
    sift = cv2.SIFT_create(nfeatures=nfeatures, contrastThreshold=0.02)
    kp, des = sift.detectAndCompute(u8, mask)
    pts = np.array([k.pt for k in kp], np.float32).reshape(-1, 2)
    return pts, des


def match(des_s, des_o, ratio=0.8):
    if des_s is None or des_o is None or len(des_s) < 8 or len(des_o) < 8:
        return np.zeros((0, 2), int)
    bf = cv2.BFMatcher(cv2.NORM_L2)
    out = []
    for m in bf.knnMatch(des_s, des_o, k=2):
        if len(m) == 2 and m[0].distance < ratio * m[1].distance:
            out.append((m[0].queryIdx, m[0].trainIdx))
    return np.array(out, int).reshape(-1, 2)


# ---------------------------------------------------------------- photometry

class Tone:
    """Source value -> output value: monotone curve times radial falloff."""

    def __init__(self):
        self.xk = np.array([0.0, 1.0])
        self.yk = np.array([0.0, 1.0])
        self.b = 0.0
        self.c = 0.0

    def vig(self, r2):
        return np.exp(self.b * r2 + self.c * r2 * r2).astype(np.float32)

    def apply(self, s, r2):
        return (np.interp(s, self.xk, self.yk).astype(np.float32) * self.vig(r2)).astype(np.float32)

    def fit(self, s, o, r2, iters=3):
        if s.size < 500:
            return
        for _ in range(iters):
            t = o / self.vig(r2)
            qs = np.unique(np.quantile(s, np.linspace(0, 1, 49)))
            if qs.size < 3:
                return
            idx = np.clip(np.searchsorted(qs, s) - 1, 0, qs.size - 2)
            xk, yk = [], []
            for k in range(qs.size - 1):
                sel = idx == k
                if sel.sum() < 20:
                    continue
                xk.append(np.median(s[sel]))
                yk.append(np.median(t[sel]))
            if len(xk) < 2:
                return
            xk = np.array(xk)
            yk = np.maximum.accumulate(np.array(yk))
            self.xk = np.concatenate([[0.0], xk, [max(1.0, xk[-1] + 1e-3)]])
            slope = (yk[-1] - yk[-2]) / max(xk[-1] - xk[-2], 1e-4) if len(xk) > 1 else 1.0
            self.yk = np.concatenate([[max(0.0, yk[0] - xk[0] * max(slope, 0))], yk,
                                      [yk[-1] + max(slope, 0) * (self.xk[-1] - xk[-1])]])
            f = np.interp(s, self.xk, self.yk)
            sel = (f > 0.04) & (f < 0.92) & (o > 0.02) & (o < 0.95)
            if sel.sum() < 500:
                continue
            lr = np.log(o[sel] + EPS) - np.log(f[sel] + EPS)
            A = np.stack([r2[sel], r2[sel] ** 2], 1)
            # robust: drop the worst 20 % and refit
            coef = np.linalg.lstsq(A, lr, rcond=None)[0]
            res = np.abs(A @ coef - lr)
            keep = res < np.quantile(res, 0.8)
            coef = np.linalg.lstsq(A[keep], lr[keep], rcond=None)[0]
            self.b, self.c = float(np.clip(coef[0], -2, 2)), float(np.clip(coef[1], -2, 2))


# ---------------------------------------------------------------- per source

class Source:
    def __init__(self, path, idx):
        self.path = str(path)
        self.idx = idx
        self.ok = False


def register_source(src, O_u8, o_pts, o_des, out_shape, cache_dir, log):
    bgr, _ = read_image(src.path, cache_dir)
    g = luma(bgr)
    del bgr
    src.h, src.w = g.shape
    src.gray = g
    f = min(1.0, 1800.0 / max(src.w, src.h))
    small = cv2.resize(g, (int(src.w * f), int(src.h * f)), interpolation=cv2.INTER_AREA) if f < 1 else g
    s_pts, s_des = sift_features(to_u8(small), 10000)
    s_pts = s_pts / f
    m = match(s_des, o_des)
    if len(m) < 30:
        log(f'  {Path(src.path).name}: only {len(m)} matches, skipped')
        return False
    sp, op = s_pts[m[:, 0]], o_pts[m[:, 1]]
    thr0 = 0.012 * math.hypot(src.w, src.h)
    H, inl = cv2.findHomography(op, sp, cv2.USAC_MAGSAC, thr0, maxIters=20000, confidence=0.9999)
    if H is None or inl is None or inl.sum() < 25:
        log(f'  {Path(src.path).name}: homography failed ({len(m)} matches), skipped')
        return False
    inl = inl.ravel() > 0
    c = op[inl].mean(0)
    half = max(np.ptp(op[inl][:, 0]), np.ptp(op[inl][:, 1])) / 2 + 1.0
    mp = Mapping(H, c, half)
    for thr in (thr0 * 1.5, thr0, thr0 * 0.5, thr0 * 0.25, max(2.0, thr0 * 0.12), max(1.5, thr0 * 0.08)):
        r = mp.residual(op, sp)
        inl = r < thr
        if inl.sum() < 25:
            break
        deg = 4 if inl.sum() > 600 else 3 if inl.sum() > 150 else 1
        mp.center = op[inl].mean(0)
        mp.half = max(np.ptp(op[inl][:, 0]), np.ptp(op[inl][:, 1])) / 2 + 1.0
        mp.fit_poly(op[inl], sp[inl], np.ones(inl.sum()), deg)
    r = mp.residual(op, sp)
    inl = r < max(1.5, thr0 * 0.08)
    src.map = mp
    src.match_o, src.match_s = op[inl], sp[inl]
    src.n_inliers = int(inl.sum())
    src.match_rms = float(np.sqrt(np.mean(r[inl] ** 2))) if inl.any() else float('nan')
    # footprint bbox on a coarse grid
    H_, W_ = out_shape
    step = 8
    gy, gx = np.mgrid[0:H_:step, 0:W_:step].astype(np.float64)
    sx, sy = mp(gx.ravel(), gy.ravel())
    inside = ((sx >= 0) & (sx < src.w - 1) & (sy >= 0) & (sy < src.h - 1)).reshape(gx.shape)
    # the polynomial is only trusted near its matches: restrict to their hull (+ margin)
    hull = cv2.convexHull(op[inl].astype(np.float32)) if inl.sum() >= 3 else None
    if hull is not None:
        # dilate on the coarse grid (a full-res dilation by ~15 % of the
        # footprint is far too slow), then upsample
        hs = np.zeros(gx.shape, np.uint8)
        cv2.fillConvexPoly(hs, np.round(hull / step).astype(np.int32), 1)
        rad = int(0.15 * max(np.ptp(op[inl][:, 0]), np.ptp(op[inl][:, 1])) / step) + 1
        hs = cv2.dilate(hs, cv2.getStructuringElement(cv2.MORPH_ELLIPSE, (2 * rad + 1, 2 * rad + 1)))
        inside &= hs > 0
        hm = cv2.resize(hs, (gx.shape[1] * step, gx.shape[0] * step), interpolation=cv2.INTER_NEAREST)[:H_, :W_]
    if not inside.any():
        log(f'  {Path(src.path).name}: empty footprint, skipped')
        return False
    ys, xs = np.nonzero(inside)
    x0 = max(0, xs.min() * step - step)
    x1 = min(W_, xs.max() * step + 2 * step)
    y0 = max(0, ys.min() * step - step)
    y1 = min(H_, ys.max() * step + 2 * step)
    src.bbox = (x0, y0, x1, y1)
    src.hull_mask = None if hull is None else hm[y0:y1, x0:x1]
    log(f'  {Path(src.path).name}: {len(m)} matches, {src.n_inliers} inliers, rms {src.match_rms:.2f} src px, '
        f'poly deg {mp.deg}, bbox {src.bbox}')
    src.ok = True
    return True


def warp_source(src):
    x0, y0, x1, y1 = src.bbox
    gy, gx = np.mgrid[y0:y1, x0:x1].astype(np.float64)
    sx, sy = src.map(gx.ravel(), gy.ravel())
    sx = sx.reshape(gx.shape).astype(np.float32)
    sy = sy.reshape(gx.shape).astype(np.float32)
    # local scale: source px per analysis px
    jx = np.gradient(sx, axis=1)
    jy = np.gradient(sy, axis=0)
    jxy = np.gradient(sx, axis=0)
    jyx = np.gradient(sy, axis=1)
    det = np.abs(jx * jy - jxy * jyx)
    inside = (sx >= 1) & (sx < src.w - 2) & (sy >= 1) & (sy < src.h - 2)
    if src.hull_mask is not None:
        inside &= src.hull_mask > 0
    src.scale = float(np.sqrt(np.median(det[inside]))) if inside.any() else 1.0
    # prefilter the source to the analysis resolution before sampling
    f = 1.0 / max(src.scale, 1.0)
    if f < 0.999:
        small = cv2.resize(src.gray, (max(2, int(src.w * f)), max(2, int(src.h * f))), interpolation=cv2.INTER_AREA)
        fx, fy = small.shape[1] / src.w, small.shape[0] / src.h
        src.warped = cv2.remap(small, (sx + 0.5) * fx - 0.5, (sy + 0.5) * fy - 0.5, cv2.INTER_LINEAR,
                               borderMode=cv2.BORDER_REFLECT)
    else:
        src.warped = cv2.remap(src.gray, sx, sy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REFLECT)
    cx, cy = (src.w - 1) / 2, (src.h - 1) / 2
    src.r2 = (((sx - cx) ** 2 + (sy - cy) ** 2) / (cx * cx + cy * cy)).astype(np.float32)
    m = inside.astype(np.uint8)
    m = cv2.erode(m, np.ones((5, 5), np.uint8))
    src.mask = m.astype(np.float32)
    src.sx, src.sy = sx, sy


def refine_with_flow(src, O, owner_ok):
    """Dense sub-pixel refinement from pixels where this source alone explains the output."""
    x0, y0, x1, y1 = src.bbox
    Oc = O[y0:y1, x0:x1]
    S = src.matched
    valid = (src.mask > 0) & (owner_ok > 0)
    if valid.sum() < 2000:
        return 0
    I0 = to_u8(Oc, valid, clahe=True)
    I1 = to_u8(S, valid, clahe=True)
    dis = cv2.DISOpticalFlow_create(cv2.DISOPTICAL_FLOW_PRESET_MEDIUM)
    flow = dis.calc(I0, I1, None)
    # reliability: textured, consistent after warping, small flow
    gx = cv2.Sobel(Oc, cv2.CV_32F, 1, 0, ksize=3)
    gy = cv2.Sobel(Oc, cv2.CV_32F, 0, 1, ksize=3)
    gm = np.hypot(gx, gy)
    thr_g = np.quantile(gm[valid], 0.6)
    mag = np.hypot(flow[..., 0], flow[..., 1])
    ok = valid & (gm > thr_g) & (mag < 6.0)
    hh, ww = Oc.shape
    gyy, gxx = np.mgrid[0:hh, 0:ww].astype(np.float32)
    w1 = cv2.remap(S, gxx + flow[..., 0], gyy + flow[..., 1], cv2.INTER_LINEAR)
    e = box(np.abs(w1 - Oc), 7)
    ok &= e < np.quantile(e[valid], 0.5)
    ys, xs = np.nonzero(ok[::4, ::4])
    ys, xs = ys * 4, xs * 4
    if ys.size < 500:
        return 0
    if ys.size > 60000:
        sel = np.random.default_rng(0).choice(ys.size, 60000, replace=False)
        ys, xs = ys[sel], xs[sel]
    tx = xs + flow[ys, xs, 0]
    ty = ys + flow[ys, xs, 1]
    psx = sample(src.sx, tx, ty)
    psy = sample(src.sy, tx, ty)
    o = np.stack([xs + x0, ys + y0], 1).astype(np.float64)
    s = np.stack([psx, psy], 1).astype(np.float64)
    allo = np.concatenate([o, src.match_o])
    alls = np.concatenate([s, src.match_s])
    wts = np.concatenate([np.full(len(o), 0.5), np.full(len(src.match_o), 2.0)])
    r = src.map.residual(allo, alls)
    keep = r < max(2.0, np.quantile(r, 0.9))
    deg = max(src.map.deg, 4)
    src.map.fit_poly(allo[keep], alls[keep], wts[keep], deg)
    src.flow_rms = float(np.sqrt(np.mean(src.map.residual(allo[keep], alls[keep]) ** 2)))
    return int(keep.sum())


def sample(img, x, y):
    """Bilinear lookup of img at scattered points (cv2.remap caps rows at 32767)."""
    n = x.size
    k = 4096
    pad = (-n) % k
    xx = np.concatenate([x.astype(np.float32), np.zeros(pad, np.float32)]).reshape(-1, k)
    yy = np.concatenate([y.astype(np.float32), np.zeros(pad, np.float32)]).reshape(-1, k)
    return cv2.remap(img, xx, yy, cv2.INTER_LINEAR, borderMode=cv2.BORDER_REPLICATE).ravel()[:n]


# ---------------------------------------------------------------- pair analysis

D_EDGES = np.array(sorted(set([0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64,
                               80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640, 768, 1024,
                               1536, 2048])), np.float64)


def wmedian(v, w):
    if v.size == 0 or w.sum() <= 0:
        return float('nan')
    o = np.argsort(v)
    cw = np.cumsum(w[o])
    return float(v[o][np.searchsorted(cw, cw[-1] * 0.5)])


def profile(d, v, w, maxd):
    """Weighted-median profile of v over signed distance d (bins symmetric)."""
    edges = D_EDGES[D_EDGES <= maxd]
    centers, vals, wsum = [], [], []
    for sgn in (-1, 1):
        for a, b in zip(edges[:-1], edges[1:]):
            lo, hi = (a, b) if sgn > 0 else (-b, -a)
            sel = (d >= lo) & (d < hi) if sgn > 0 else (d > lo) & (d <= hi)
            if sel.sum() < 30:
                continue
            centers.append((lo + hi) / 2)
            vals.append(wmedian(v[sel], w[sel]))
            wsum.append(float(w[sel].sum()))
    o = np.argsort(centers)
    return np.array(centers)[o], np.array(vals)[o], np.array(wsum)[o]


def pooled_profile(d, dO, dAB, maxd):
    edges = D_EDGES[D_EDGES <= maxd]
    centers, vals, wsum = [], [], []
    num_all = dO * dAB
    den_all = dAB * dAB
    tot = den_all.sum()
    for sgn in (-1, 1):
        for a, b in zip(edges[:-1], edges[1:]):
            sel = (d >= a) & (d < b) if sgn > 0 else (d > -b) & (d <= -a)
            if sel.sum() < 50:
                continue
            den = den_all[sel].sum()
            if den <= 1e-9 * tot:
                continue
            centers.append(sgn * (a + b) / 2)
            vals.append(num_all[sel].sum() / den)
            wsum.append(den)
    o = np.argsort(centers)
    return np.array(centers)[o], np.array(vals)[o], np.array(wsum)[o]


def ramp_width(c, a, lo=0.1, hi=0.9):
    """10-90 width of an alpha profile that rises from ~0 (d<0) to ~1 (d>0).

    Returns (width, censored, center).
    """
    if c.size < 4:
        return float('nan'), True, float('nan')
    neg = c < 0
    pos = c > 0
    censored = False

    def crossing(side, level):
        nonlocal censored
        cs, vs = c[side], a[side]
        if side is neg:
            cs, vs = cs[::-1], vs[::-1]  # walk outward from the seam
            hit = np.nonzero(vs <= level)[0]
        else:
            hit = np.nonzero(vs >= level)[0]
        if hit.size == 0:
            censored = True
            return cs[-1] if cs.size else 0.0
        k = hit[0]
        if k == 0:
            return cs[0]
        x0, x1, y0, y1 = cs[k - 1], cs[k], vs[k - 1], vs[k]
        return x0 + (level - y0) * (x1 - x0) / (y1 - y0 + EPS)

    # the 10 % point is normally on the negative side, but allow it to sit on
    # either side of the inferred seam (asymmetric ramps)
    allc = c
    order = np.argsort(allc)
    cc, aa = allc[order], a[order]
    # monotone envelope (pool adjacent violators, unweighted) for robustness
    y = aa.astype(np.float64).copy()
    blocks = [[v, 1] for v in y]
    out = []
    for v, n in blocks:
        out.append([v, n])
        while len(out) > 1 and out[-2][0] > out[-1][0]:
            v2, n2 = out.pop()
            v1, n1 = out.pop()
            out.append([(v1 * n1 + v2 * n2) / (n1 + n2), n1 + n2])
    iso = np.concatenate([[v] * n for v, n in out])
    if iso[0] > lo + 0.05 or iso[-1] < hi - 0.05:
        censored = True

    def cross(level):
        k = np.nonzero(iso >= level)[0]
        if k.size == 0:
            return cc[-1]
        k = k[0]
        if k == 0:
            return cc[0]
        x0, x1, y0, y1 = cc[k - 1], cc[k], iso[k - 1], iso[k]
        return x0 + (level - y0) * (x1 - x0) / max(y1 - y0, EPS)

    d10, d50, d90 = cross(lo), cross(0.5), cross(hi)
    return float(d90 - d10), censored, float(d50)


def analyze_pair(i, j, A, B, O, Ovalid, owner, crop, sigmas, scale_ij, dbg=None, args_kappa=0.5):
    x0, y0, x1, y1 = crop
    Ac, Am = A['img'][y0:y1, x0:x1], A['mask'][y0:y1, x0:x1]
    Bc, Bm = B['img'][y0:y1, x0:x1], B['mask'][y0:y1, x0:x1]
    Oc, Om = O[y0:y1, x0:x1], Ovalid[y0:y1, x0:x1]
    own = owner[y0:y1, x0:x1]
    ov = (Am > 0) & (Bm > 0) & (Om > 0)
    own_i = (own == i) & ov
    own_j = (own == j) & ov
    if own_i.sum() < 200 or own_j.sum() < 200:
        return None
    di = cv2.distanceTransform((own != j).astype(np.uint8), cv2.DIST_L2, 5)
    dj = cv2.distanceTransform((own != i).astype(np.uint8), cv2.DIST_L2, 5)
    d = np.where(own_i, di, np.where(own_j, -dj, np.nan)).astype(np.float32)
    pair_px = own_i | own_j
    seam = pair_px & (np.abs(d) <= 1.5)
    seam_len = float(seam.sum()) / 2.0
    res = {'pair': [int(i), int(j)], 'overlap_px': int(pair_px.sum()), 'seam_len_px': seam_len,
           'scale_src_per_out': scale_ij}
    maxd = float(np.nanmax(np.abs(d[pair_px]))) if pair_px.any() else 0.0

    Ab, As = band_stack(Ac, Am, sigmas)
    Bb, Bs = band_stack(Bc, Bm, sigmas)
    Ob, Os = band_stack(Oc, Om, sigmas)
    widths = []
    alpha_hf = None
    for k in range(len(sigmas) - 1):
        sup = (As[k] > 0.98) & (Bs[k] > 0.98) & (Os[k] > 0.98) & pair_px
        if sup.sum() < 300:
            widths.append(None)
            continue
        dO = Ob[k] - Bb[k]
        dAB = Ab[k] - Bb[k]
        # pooled least squares per signed-distance bin: alpha(d) =
        # sum(dO*dAB) / sum(dAB^2) over every pixel at that distance from the
        # seam. No spatial window, so the only smoothing is the band filter.
        # keep pixels whose A/B disagreement is real, not resampling noise:
        # resampling differences scale with the band's own texture energy, so
        # require the local disagreement to reach half the mean source energy
        wl = odd(max(9, 2 * sigmas[k + 1] + 1))
        dl = box(dAB * dAB, wl)
        el = 0.5 * (box(Ab[k] * Ab[k], wl) + box(Bb[k] * Bb[k], wl))
        sel = sup & (dl > args_kappa * el)
        if sel.sum() < 300:
            widths.append(None)
            continue
        c, a, wsum = pooled_profile(d[sel], dO[sel], dAB[sel], maxd)
        if c.size < 4:
            widths.append(None)
            continue
        wdt, cens, ctr = ramp_width(c, np.clip(a, 0, 1))
        # intrinsic spread of the pooled band estimate: a hard step measures
        # ~1.0 x the band's upper sigma (calibrated on white noise; see the
        # study report), deconvolved in quadrature
        weff = 1.0 * sigmas[k + 1]
        wcorr = math.sqrt(max(0.0, wdt * wdt - weff * weff)) if np.isfinite(wdt) else float('nan')
        widths.append({'band': k, 'sigma_out': [sigmas[k], sigmas[k + 1]],
                       'sigma_src': [sigmas[k] * scale_ij, sigmas[k + 1] * scale_ij],
                       'width_out': wdt, 'width_out_deconv': wcorr, 'width_src': wdt * scale_ij,
                       'width_src_deconv': wcorr * scale_ij,
                       'censored': bool(cens), 'center_out': ctr, 'filter_floor_out': weff,
                       'n_px': int(sel.sum()), 'range_out': maxd,
                       'profile': {'d': c.round(2).tolist(), 'alpha': np.round(a, 3).tolist(),
                                   'energy': np.round(wsum / max(wsum.max(), EPS), 3).tolist()}})
    res['bands'] = widths

    # ---- doubling / ghost residuals on the detail bands 1..3 (sigma 1-8 out
    # px). Band 0 (finest) is skipped: sub-pixel registration error and the
    # stitchers' different demosaic/sharpening dominate it.
    hb = list(range(1, min(4, len(sigmas) - 1)))
    Ahf = sum(Ab[k] for k in hb)
    Bhf = sum(Bb[k] for k in hb)
    Ohf = sum(Ob[k] for k in hb)
    nhf = hb[-1] + 1
    sup = (As[nhf - 1] > 0.98) & (Bs[nhf - 1] > 0.98) & (Os[nhf - 1] > 0.98) & pair_px
    w9 = 9
    eA = box((Ohf - Ahf) ** 2, w9)
    eB = box((Ohf - Bhf) ** 2, w9)
    dAB = Ahf - Bhf
    num = box((Ohf - Bhf) * dAB, w9)
    den = box(dAB * dAB, w9)
    al = np.clip(num / np.maximum(den, 1e-12), 0, 1)
    eBl = box((Ohf - (al * Ahf + (1 - al) * Bhf)) ** 2, w9)
    E = box(Ohf * Ohf, w9)
    e1 = np.where(own_i, eA, eB)  # residual against the inferred owner
    res['hf'] = {'sum_single': float(e1[sup].sum()), 'sum_blend': float(eBl[sup].sum()),
                 'sum_energy': float(E[sup].sum()), 'sum_disagree': float(den[sup].sum()), 'n': int(sup.sum())}
    # seam-band (|d|<=16 out px) doubling, normalized by the disagreement there
    band = sup & (np.abs(d) <= 16)
    res['hf']['band_single'] = float(e1[band].sum())
    res['hf']['band_disagree'] = float(den[band].sum())
    res['hf']['band_energy'] = float(E[band].sum())
    res['hf']['band_n'] = int(band.sum())

    # ---- seam disparity: DIS flow between the two sources, read on the seam
    vis = (Am > 0) & (Bm > 0)
    IA = to_u8(Ac, vis, clahe=True)
    IB = to_u8(Bc, vis, clahe=True)
    dis = cv2.DISOpticalFlow_create(cv2.DISOPTICAL_FLOW_PRESET_MEDIUM)
    fl = dis.calc(IA, IB, None)
    gx = cv2.Sobel(gblur(Ac, 1.0), cv2.CV_32F, 1, 0, ksize=3)
    gy = cv2.Sobel(gblur(Ac, 1.0), cv2.CV_32F, 0, 1, ksize=3)
    gm = np.hypot(gx, gy)
    sm = seam & vis
    if sm.sum() > 50:
        thr = np.quantile(gm[vis], 0.7)
        e = sm & (gm > thr)
        if e.sum() > 20:
            nx, ny = gx[e] / (gm[e] + EPS), gy[e] / (gm[e] + EPS)
            perp = np.abs(fl[..., 0][e] * nx + fl[..., 1][e] * ny)
            perp = np.minimum(perp, 20.0)
            res['seam_disparity'] = {'mean_src': float(np.average(perp, weights=gm[e]) * scale_ij),
                                     'p90_src': float(np.quantile(perp, 0.9) * scale_ij),
                                     'frac_gt1px_src': float(np.mean(perp * scale_ij > 1.0)),
                                     'n_edge_px': int(e.sum())}

    # ---- line continuity on the OUTPUT: LSD segments crossing the seam
    res['lines'] = line_continuity(Oc, Om, d, pair_px, scale_ij)

    # ---- exposure step across the seam (linear light, low-pass)
    sig_lp = 4.0
    lO, _ = blur_nc(srgb_to_linear(Oc), Om, sig_lp)
    lA, _ = blur_nc(srgb_to_linear(Ac), Am, sig_lp)
    lB, _ = blur_nc(srgb_to_linear(Bc), Bm, sig_lp)
    ok = pair_px & (lO > 0.003) & (lA > 0.003) & (lB > 0.003)
    if ok.sum() > 500:
        r = np.log2(lO + EPS) - 0.5 * (np.log2(lA + EPS) + np.log2(lB + EPS))
        mm = np.log2(lA + EPS) - np.log2(lB + EPS)
        c, v, _ = profile(d[ok], r[ok], np.ones(ok.sum()), min(maxd, 256))
        def side(lo, hi):
            s = (c >= lo) & (c <= hi)
            return float(np.median(v[s])) if s.any() else float('nan')
        step16 = abs(side(8, 24) - side(-24, -8))
        slope = np.abs(np.diff(v) / np.maximum(np.diff(c), EPS)) if c.size > 1 else np.array([0.0])
        near = (np.abs((c[1:] + c[:-1]) / 2) <= 64) if c.size > 1 else np.array([True])
        res['exposure'] = {'mismatch_ev_median': float(np.median(np.abs(mm[ok]))),
                           'step_ev_16px': step16,
                           'max_slope_ev_per_100src': float(slope[near].max() * 100.0 / scale_ij) if near.any() else 0.0,
                           'profile': {'d': c.round(1).tolist(), 'r_ev': np.round(v, 4).tolist()}}
    if dbg is not None:
        dbg_pair(dbg, i, j, Oc, d, pair_px, al)
    return res


def line_continuity(Oc, Om, d, pair_px, scale):
    """Break and kink of output line segments that cross the seam."""
    u = to_u8(Oc, Om, clahe=False)
    lsd = cv2.createLineSegmentDetector(cv2.LSD_REFINE_STD)
    lines = lsd.detect(u)[0]
    out = {'n_crossing': 0, 'breaks_src': [], 'kinks_deg': []}
    if lines is None:
        return summarize_lines(out)
    lines = lines.reshape(-1, 4)
    L = np.hypot(lines[:, 2] - lines[:, 0], lines[:, 3] - lines[:, 1])
    lines = lines[L >= 12]
    h, w = d.shape
    dd = np.nan_to_num(d, nan=0.0)

    def dval(x, y):
        xi, yi = int(np.clip(round(x), 0, w - 1)), int(np.clip(round(y), 0, h - 1))
        return dd[yi, xi] if pair_px[yi, xi] else np.nan

    gx = cv2.Sobel(gblur(Oc, 0.8), cv2.CV_32F, 1, 0, ksize=3)
    gy = cv2.Sobel(gblur(Oc, 0.8), cv2.CV_32F, 0, 1, ksize=3)
    cands = []
    for (xa, ya, xb, yb) in lines:
        da, db = dval(xa, ya), dval(xb, yb)
        if np.isnan(da) or np.isnan(db):
            continue
        if da * db < 0 and min(abs(da), abs(db)) >= 6:
            cands.append((xa, ya, xb, yb))
    # also join segment pairs that end near the seam on opposite sides
    ends = []
    for (xa, ya, xb, yb) in lines:
        da, db = dval(xa, ya), dval(xb, yb)
        if np.isnan(da) or np.isnan(db) or da * db < 0:
            continue
        for (px, py, qx, qy, dp) in ((xa, ya, xb, yb, da), (xb, yb, xa, ya, db)):
            if abs(dp) <= 6:
                ends.append((px, py, qx, qy, np.sign(dval(qx, qy) or dp)))
    used = np.zeros(len(ends), bool)
    if ends:
        E_ = np.array(ends, np.float64)
        # direction pointing from the far end towards the seam end
        th = np.arctan2(E_[:, 1] - E_[:, 3], E_[:, 0] - E_[:, 2])
        for a in range(len(ends)):
            if used[a]:
                continue
            dist = np.hypot(E_[:, 0] - E_[a, 0], E_[:, 1] - E_[a, 1])
            # the partner points the opposite way (towards the seam from the other side)
            dt = np.abs((th[a] - (th + np.pi) + np.pi) % (2 * np.pi) - np.pi)
            ok = (~used) & (E_[:, 4] * E_[a, 4] < 0) & (dist <= 14) & (dt <= math.radians(8))
            ok[a] = False
            if not ok.any():
                continue
            b = int(np.nonzero(ok)[0][np.argmin(dist[ok])])
            cands.append((E_[a, 2], E_[a, 3], E_[b, 2], E_[b, 3]))
            used[a] = used[b] = True
    for (xa, ya, xb, yb) in cands:
        r = measure_crossing(xa, ya, xb, yb, dd, pair_px, gx, gy)
        if r is None:
            continue
        out['n_crossing'] += 1
        out['breaks_src'].append(r[0] * scale)
        out['kinks_deg'].append(r[1])
    return summarize_lines(out)


def measure_crossing(xa, ya, xb, yb, dd, pair_px, gx, gy):
    L = math.hypot(xb - xa, yb - ya)
    tx, ty = (xb - xa) / L, (yb - ya) / L
    nx, ny = -ty, tx
    # locate the seam crossing along the segment
    ts = np.linspace(0, L, int(L) + 1)
    px, py = xa + tx * ts, ya + ty * ts
    h, w = dd.shape
    xi = np.clip(np.round(px).astype(int), 0, w - 1)
    yi = np.clip(np.round(py).astype(int), 0, h - 1)
    dv = dd[yi, xi]
    sgn = np.sign(dv)
    flips = np.nonzero(sgn[:-1] * sgn[1:] < 0)[0]
    if flips.size == 0:
        return None
    t0 = ts[flips[0]]
    offs = np.arange(-4, 4.01, 0.25)
    fits = {}
    for side in (-1, 1):
        ss, os_ = [], []
        for s in np.arange(4, 25, 1.0):
            t = t0 + side * s
            if t < 0 or t > L:
                continue
            cx, cy = xa + tx * t, ya + ty * t
            qx = (cx + nx * offs).astype(np.float32)
            qy = (cy + ny * offs).astype(np.float32)
            if qx.min() < 1 or qy.min() < 1 or qx.max() > w - 2 or qy.max() > h - 2:
                continue
            g = np.abs(cv2.remap(gx, qx[None], qy[None], cv2.INTER_LINEAR)[0] * nx +
                       cv2.remap(gy, qx[None], qy[None], cv2.INTER_LINEAR)[0] * ny)
            g = np.maximum(g - g.min(), 0)
            if g.sum() <= 0:
                continue
            ss.append(side * s)
            os_.append(float((g * offs).sum() / g.sum()))
        if len(ss) < 5:
            return None
        A = np.stack([np.ones(len(ss)), ss], 1)
        fits[side] = np.linalg.lstsq(A, np.array(os_), rcond=None)[0]
    brk = abs(fits[1][0] - fits[-1][0])
    kink = abs(math.degrees(math.atan(fits[1][1]) - math.atan(fits[-1][1])))
    return brk, kink


def summarize_lines(o):
    b = np.array(o['breaks_src'])
    k = np.array(o['kinks_deg'])
    return {'n_crossing': o['n_crossing'],
            'break_median_src': float(np.median(b)) if b.size else None,
            'break_p90_src': float(np.quantile(b, 0.9)) if b.size else None,
            'frac_break_gt1_src': float(np.mean(b > 1.0)) if b.size else None,
            'kink_median_deg': float(np.median(k)) if k.size else None,
            'kink_p90_deg': float(np.quantile(k, 0.9)) if k.size else None,
            'breaks_src': [round(float(x), 3) for x in b], 'kinks_deg': [round(float(x), 3) for x in k]}


def dbg_pair(dbg, i, j, Oc, d, pair_px, al):
    v = np.dstack([Oc] * 3)
    v = np.clip(v * 255, 0, 255).astype(np.uint8)
    seam = pair_px & (np.abs(np.nan_to_num(d)) <= 1.0)
    v[seam] = (0, 0, 255)
    cv2.imwrite(str(Path(dbg) / f'pair_{i}_{j}_seam.jpg'), v, [cv2.IMWRITE_JPEG_QUALITY, 85])
    cv2.imwrite(str(Path(dbg) / f'pair_{i}_{j}_alpha_hf.png'), np.clip(np.where(pair_px, al, 0.5) * 255, 0, 255).astype(np.uint8))


# ---------------------------------------------------------------- driver

def run(args):
    t0 = time.time()
    logf = []

    def log(s):
        print(s, flush=True)
        logf.append(s)

    cache = Path(args.cache_dir)
    obgr, oalpha = read_image(args.output, cache, keep_alpha=True)
    H0, W0 = obgr.shape[:2]
    s = min(1.0, args.max_dim / max(H0, W0))
    if s < 1.0:
        obgr = cv2.resize(obgr, (int(round(W0 * s)), int(round(H0 * s))), interpolation=cv2.INTER_AREA)
        if oalpha is not None:
            oalpha = cv2.resize(oalpha, (obgr.shape[1], obgr.shape[0]), interpolation=cv2.INTER_AREA)
    O = luma(obgr)
    del obgr
    Hh, Ww = O.shape
    Ovalid = (oalpha > 0.99).astype(np.float32) if oalpha is not None else np.ones_like(O)
    Ovalid = cv2.erode(Ovalid, np.ones((5, 5), np.uint8))
    log(f'output {W0}x{H0} -> analysis {Ww}x{Hh} (scale {s:.4f}), alpha={"yes" if oalpha is not None else "no"}')
    O_u8 = to_u8(O, Ovalid)
    o_pts, o_des = sift_features(O_u8, 60000, (Ovalid > 0).astype(np.uint8))
    log(f'output features: {len(o_pts)}')

    sources = [Source(p, k) for k, p in enumerate(args.sources)]
    for src in sources:
        register_source(src, O_u8, o_pts, o_des, (Hh, Ww), cache, log)
    good = [s_ for s_ in sources if s_.ok]
    if len(good) < 2:
        raise SystemExit('fewer than two sources registered')

    def ownership_pass():
        """Per-pixel owner = the source that best explains the output.

        Ownership is only decided where the best and second-best sources
        disagree (otherwise any label explains the output equally and a
        noise-driven label would invent seams); undecided pixels take the
        label of the nearest decided pixel.
        """
        best = np.full((Hh, Ww), np.inf, np.float32)
        second = np.full((Hh, Ww), np.inf, np.float32)
        bval = np.zeros((Hh, Ww), np.float32)
        sval = np.zeros((Hh, Ww), np.float32)
        owner = np.full((Hh, Ww), -1, np.int16)
        cover = np.zeros((Hh, Ww), np.uint8)
        for src in good:
            x0, y0, x1, y1 = src.bbox
            m = (src.mask > 0) & (Ovalid[y0:y1, x0:x1] > 0)
            e = gblur(np.abs(O[y0:y1, x0:x1] - src.matched), 4.0)
            e = np.where(m, e, np.inf)
            sb, ss = best[y0:y1, x0:x1], second[y0:y1, x0:x1]
            bv, sv = bval[y0:y1, x0:x1], sval[y0:y1, x0:x1]
            ow = owner[y0:y1, x0:x1]
            upd = e < sb
            upd2 = ~upd & (e < ss)
            ss[upd] = sb[upd]
            sv[upd] = bv[upd]
            sb[upd] = e[upd]
            bv[upd] = src.matched[upd]
            ow[upd] = src.idx
            ss[upd2] = e[upd2]
            sv[upd2] = src.matched[upd2]
            cover[y0:y1, x0:x1] += m.astype(np.uint8)
        multi = cover >= 2
        dis = gblur(np.where(multi, np.abs(bval - sval), 0).astype(np.float32), 4.0)
        margin = np.where(multi, second - best, 0)
        floor = max(0.004, float(np.quantile(dis[multi], 0.3))) if multi.any() else 0.004
        decided = (cover == 1) | (multi & (dis > floor) & (margin > 0.3 * dis))
        undecided = multi & ~decided
        if undecided.any() and decided.any():
            sites = (~decided).astype(np.uint8)  # zeros = decided pixels
            _, lab = cv2.distanceTransformWithLabels(sites, cv2.DIST_L2, 5, labelType=cv2.DIST_LABEL_PIXEL)
            dy, dx = np.nonzero(sites == 0)
            site_owner = owner[dy, dx]
            prop = site_owner[np.clip(lab - 1, 0, len(site_owner) - 1)]
            # only accept a propagated label whose source covers the pixel
            okp = np.zeros_like(undecided)
            for src in good:
                x0, y0, x1, y1 = src.bbox
                sub = undecided[y0:y1, x0:x1] & (prop[y0:y1, x0:x1] == src.idx) & (src.mask > 0)
                okp[y0:y1, x0:x1] |= sub
            owner = np.where(okp, prop, owner).astype(np.int16)
        lab = (owner + 1).astype(np.uint8)
        lab = cv2.medianBlur(lab, 5)
        owner = np.where(cover > 0, lab.astype(np.int16) - 1, -1).astype(np.int16)
        return owner, cover, best

    for src in good:
        warp_source(src)
        x0, y0, x1, y1 = src.bbox
        src.tone = Tone()
        m = (src.mask > 0) & (Ovalid[y0:y1, x0:x1] > 0)
        src.tone.fit(src.warped[m][::7], O[y0:y1, x0:x1][m][::7], src.r2[m][::7])
        src.matched = src.tone.apply(src.warped, src.r2)
    owner, cover, best = ownership_pass()

    # exclusive/owned refits, flow refinement, second tone fit
    for it in range(args.refine_iters):
        for src in good:
            x0, y0, x1, y1 = src.bbox
            own = (owner[y0:y1, x0:x1] == src.idx)
            e = best[y0:y1, x0:x1]
            okp = own & np.isfinite(e)
            if okp.sum() > 1000:
                thr = np.quantile(e[okp], 0.8)
                own_ok = (okp & (e <= thr)).astype(np.uint8)
                # stay away from the seam
                own_ok = cv2.erode(own_ok, np.ones((15, 15), np.uint8))
            else:
                own_ok = np.zeros_like(own, np.uint8)
            n = refine_with_flow(src, O, own_ok) if args.flow else 0
            warp_source(src)
            x0, y0, x1, y1 = src.bbox
            own = (owner[y0:y1, x0:x1] == src.idx) & (src.mask > 0) & (Ovalid[y0:y1, x0:x1] > 0)
            if own.sum() > 2000:
                src.tone.fit(src.warped[own][::5], O[y0:y1, x0:x1][own][::5], src.r2[own][::5])
            src.matched = src.tone.apply(src.warped, src.r2)
            log(f'  refine {it}: {Path(src.path).name} flow pts {n}, scale {src.scale:.3f} src px/out px, '
                f'falloff b={src.tone.b:+.3f} c={src.tone.c:+.3f}')
        owner, cover, best = ownership_pass()

    # canvas-sized views of each source for pair crops (views into bbox arrays)
    canv = {}
    for src in good:
        canv[src.idx] = src
    # registration floor on exclusive coverage
    floor_num = floor_den = 0.0
    sig_hf = [1, 2, 4, 8]
    for src in good:
        x0, y0, x1, y1 = src.bbox
        ex = (cover[y0:y1, x0:x1] == 1) & (src.mask > 0) & (Ovalid[y0:y1, x0:x1] > 0)
        if ex.sum() < 500:
            continue
        Sb, Ss = band_stack(src.matched, src.mask, sig_hf)
        Ob_, Os_ = band_stack(O[y0:y1, x0:x1], Ovalid[y0:y1, x0:x1], sig_hf)
        Shf, Ohf = sum(Sb), sum(Ob_)
        sup = ex & (Ss[-1] > 0.98) & (Os_[-1] > 0.98)
        floor_num += float(box((Ohf - Shf) ** 2, 9)[sup].sum())
        floor_den += float(box(Ohf * Ohf, 9)[sup].sum())
    floor = floor_num / floor_den if floor_den > 0 else float('nan')
    log(f'registration floor (HF NMSE on single-coverage px): {floor:.4f}')

    # pairs: adjacent owners
    pairs = {}
    oc = owner.astype(np.int32)
    for dy, dx in ((0, 1), (1, 0)):
        a = oc[:Hh - dy, :Ww - dx]
        b = oc[dy:, dx:]
        sel = (a != b) & (a >= 0) & (b >= 0)
        if sel.any():
            ab = np.stack([np.minimum(a[sel], b[sel]), np.maximum(a[sel], b[sel])], 1)
            u, cnt = np.unique(ab, axis=0, return_counts=True)
            for (p, q), n in zip(u, cnt):
                pairs[(int(p), int(q))] = pairs.get((int(p), int(q)), 0) + int(n)
    dbg = None
    if args.debug_dir:
        dbg = Path(args.debug_dir)
        dbg.mkdir(parents=True, exist_ok=True)
        rng = np.random.default_rng(1)
        pal = rng.integers(40, 255, (len(sources) + 1, 3)).astype(np.uint8)
        vis = pal[np.clip(owner, 0, None)]
        vis[owner < 0] = 0
        blend = (0.5 * vis + 0.5 * np.clip(O * 255, 0, 255)[..., None]).astype(np.uint8)
        cv2.imwrite(str(dbg / 'ownership.jpg'), blend, [cv2.IMWRITE_JPEG_QUALITY, 85])

    def fullview(src):
        """Lazy canvas-shaped image/mask for a source (only inside its bbox)."""
        class V:
            pass
        v = V()
        x0, y0, x1, y1 = src.bbox
        img = np.zeros((Hh, Ww), np.float32)
        msk = np.zeros((Hh, Ww), np.float32)
        img[y0:y1, x0:x1] = src.matched
        msk[y0:y1, x0:x1] = src.mask
        return {'img': img, 'mask': msk}

    results = []
    for (p, q), n in sorted(pairs.items(), key=lambda kv: -kv[1]):
        if n < 100:
            continue
        A, B = canv[p], canv[q]
        ax0, ay0, ax1, ay1 = A.bbox
        bx0, by0, bx1, by1 = B.bbox
        x0, y0 = max(ax0, bx0), max(ay0, by0)
        x1, y1 = min(ax1, bx1), min(ay1, by1)
        if x1 - x0 < 32 or y1 - y0 < 32:
            continue
        span = min(x1 - x0, y1 - y0)
        J = max(3, min(8, int(math.log2(max(8, span / 4)))))
        sigmas = [0] + [2 ** k for k in range(J)]
        scale_ij = 0.5 * (A.scale + B.scale)
        r = analyze_pair(p, q, fullview(A), fullview(B), O, Ovalid, owner, (x0, y0, x1, y1), sigmas, scale_ij, dbg,
                         args.kappa)
        if r is None:
            continue
        r['sources'] = [Path(A.path).name, Path(B.path).name]
        results.append(r)
        bw = ', '.join(f"{b['width_src']:.1f}{'+' if b['censored'] else ''}" if b and np.isfinite(b['width_src']) else '-'
                       for b in r['bands'])
        log(f'  pair {p}-{q}: overlap {r["overlap_px"]} px, seam {r["seam_len_px"]:.0f} px, widths(src px) [{bw}]')

    summary = summarize(results, floor, sources, s, (W0, H0))
    summary['elapsed_s'] = round(time.time() - t0, 1)
    summary['log'] = logf
    if args.json:
        Path(args.json).parent.mkdir(parents=True, exist_ok=True)
        Path(args.json).write_text(json.dumps({'summary': summary, 'pairs': results}, indent=1))
    print(json.dumps({k: v for k, v in summary.items() if k not in ('log', 'band_widths')}, indent=1))
    return summary


def summarize(results, floor, sources, s, out_size):
    tot = {k: 0.0 for k in ('sum_single', 'sum_blend', 'sum_energy', 'sum_disagree', 'n',
                            'band_single', 'band_disagree', 'band_energy', 'band_n')}
    for r in results:
        for k in tot:
            tot[k] += r['hf'][k]
    E = max(tot['sum_energy'], EPS)
    doubling = tot['sum_single'] / E - floor
    doubling_ratio = (tot['sum_single'] / E) / floor if floor > 0 else float('nan')
    ghost = tot['sum_blend'] / E - floor
    band_doubling = tot['band_single'] / max(tot['band_disagree'], EPS)
    # seam disparity / lines / exposure aggregated over pairs (seam-length weighted)
    sd = [(r['seam_disparity']['mean_src'], r['seam_len_px']) for r in results if 'seam_disparity' in r]
    brk = [b for r in results for b in r['lines']['breaks_src']]
    kin = [k for r in results for k in r['lines']['kinks_deg']]
    ex = [(r['exposure']['step_ev_16px'], r['exposure']['mismatch_ev_median'], r['exposure']['max_slope_ev_per_100src'],
           r['seam_len_px']) for r in results if 'exposure' in r and np.isfinite(r['exposure']['step_ev_16px'])]
    # band widths: seam-length-weighted median over pairs, per band index
    bw = {}
    for r in results:
        for b in r['bands']:
            if b and np.isfinite(b['width_src']):
                bw.setdefault(b['band'], []).append((b['width_src'], r['seam_len_px'], b['censored'],
                                                     b['sigma_src'][1], b['width_src_deconv']))
    band_widths = {}
    for k, v in sorted(bw.items()):
        arr = np.array([x[0] for x in v])
        w = np.array([x[1] for x in v])
        band_widths[str(k)] = {'width_src_median': wmedian(arr, w),
                               'width_src_deconv_median': wmedian(np.array([x[4] for x in v]), w),
                               'n_pairs': len(v),
                               'censored_frac': float(np.mean([x[2] for x in v])),
                               'sigma_src_upper_median': float(np.median([x[3] for x in v]))}
    return {
        'n_sources': len(sources), 'n_registered': sum(1 for x in sources if x.ok),
        'output_size': list(out_size), 'analysis_scale': s, 'n_pairs': len(results),
        'registration_floor_hf_nmse': floor,
        'doubling_hf_nmse_excess': doubling,
        'doubling_ratio_vs_floor': doubling_ratio,
        'ghost_hf_nmse_excess': ghost,
        'seam_band_doubling_ratio': band_doubling,
        'seam_disparity_src_mean': float(np.average([a for a, _ in sd], weights=[b for _, b in sd])) if sd else None,
        'line_crossings': len(brk),
        'line_break_median_src': float(np.median(brk)) if brk else None,
        'line_break_p90_src': float(np.quantile(brk, 0.9)) if brk else None,
        'line_frac_break_gt1_src': float(np.mean(np.array(brk) > 1.0)) if brk else None,
        'line_kink_median_deg': float(np.median(kin)) if kin else None,
        'exposure_step_ev_16px': float(np.average([a for a, *_ in ex], weights=[x[3] for x in ex])) if ex else None,
        'exposure_mismatch_ev': float(np.average([b for _, b, *_ in ex], weights=[x[3] for x in ex])) if ex else None,
        'exposure_max_slope_ev_per_100src': float(np.max([c for _, _, c, _ in ex])) if ex else None,
        'band_widths': band_widths,
        'sources': [{'path': x.path, 'ok': x.ok, 'inliers': getattr(x, 'n_inliers', 0),
                     'match_rms_src': getattr(x, 'match_rms', None), 'flow_rms_src': getattr(x, 'flow_rms', None),
                     'scale': getattr(x, 'scale', None)} for x in sources],
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--output', required=True, help='stitched panorama (any stitcher)')
    ap.add_argument('--sources', nargs='+', required=True, help='source frames')
    ap.add_argument('--json', help='write full results here')
    ap.add_argument('--max-dim', type=int, default=6000, help='analysis size cap of the output (px)')
    ap.add_argument('--cache-dir', default=str(Path.home() / '.cache' / 'seam_metric'),
                    help='decoded RAW cache')
    ap.add_argument('--debug-dir', help='write ownership/seam visualisations here')
    ap.add_argument('--refine-iters', type=int, default=1)
    ap.add_argument('--kappa', type=float, default=0.5,
                    help='blend-width pixels need local A/B disagreement > kappa x mean band energy')
    ap.add_argument('--no-flow', dest='flow', action='store_false', help='skip the dense flow refinement')
    args = ap.parse_args()
    run(args)


if __name__ == '__main__':
    sys.exit(main())
