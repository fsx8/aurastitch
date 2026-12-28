#!/usr/bin/env python3
"""Per-dimension scorecard: Panobella renders against the PTGui
references of the real-photo corpus (`corpus/manifest.json`).

Each dimension is measured on its own; nothing is folded into one score, and
the PTGui references are comparison targets, not byte truth:

- registration: SIFT matches between thumbnails, best similarity transform
  (rotation, scale, residual p50/p90 in thumbnail px);
- framing: share of PTGui's content Panobella covers, and Panobella content
  outside PTGui's;
- exposure / white balance: signed luma and RGB differences at matched patches;
- fine structure: local patch contrast ratio;
- alpha: holes enclosed by content;
- sky: horizontal luma steps inside blue daytime sky (seams through sky).

usage:
  ptgui_scorecard.py [--corpus DIR] [--case ID ...] [--render golden|run:<runs/stamp>]
                     [--out DIR] [--compare old_scorecard.json]

Needs numpy, pillow and opencv-python (cv2).
"""
import argparse
import io
import json
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageCms, ImageDraw

Image.MAX_IMAGE_PIXELS = None
cv2.setNumThreads(2)
WEIGHTS = np.float32([.2126, .7152, .0722])


def srgb(p):
    src = Image.open(p)
    alpha = src.convert('RGBA').getchannel('A')
    dest = src.convert('RGB')
    if icc := src.info.get('icc_profile'):
        profile = ImageCms.ImageCmsProfile(io.BytesIO(icc))
        dest = ImageCms.profileToProfile(dest, profile, ImageCms.createProfile('sRGB'), renderingIntent=1)
    dest.putalpha(alpha)
    return dest


def thumb(img, max_size):
    out = img.copy()
    out.thumbnail(max_size, Image.Resampling.LANCZOS)
    return np.array(out)


def match(a, q):
    def detect(arr):
        luma = cv2.cvtColor(arr, cv2.COLOR_RGBA2GRAY)
        mask = cv2.erode(np.uint8((arr[:, :, 3] == 255) * 255), np.ones((31, 31), np.uint8))
        return cv2.SIFT_create(4500, contrastThreshold=.025).detectAndCompute(luma, mask)
    ka, da = detect(a)
    kb, db = detect(q)
    m = cv2.BFMatcher()
    f = {u.queryIdx: u.trainIdx for u, v in m.knnMatch(da, db, k=2) if u.distance < .72 * v.distance}
    b = {u.queryIdx: u.trainIdx for u, v in m.knnMatch(db, da, k=2) if u.distance < .72 * v.distance}
    pairs = [(i, j) for i, j in f.items() if b.get(j) == i]
    if len(pairs) < 4:
        return []
    xy1 = np.float32([ka[i].pt for i, j in pairs])
    xy2 = np.float32([kb[j].pt for i, j in pairs])
    _, inliers = cv2.findHomography(xy1, xy2, cv2.RANSAC, 35)
    out, used = [], set()
    for (i, j), take in zip(pairs, inliers.ravel()):
        if not take:
            continue
        x, y = map(round, ka[i].pt)
        u, v = map(round, kb[j].pt)
        grid = x // 35, y // 35
        if grid in used or min(x, y, a.shape[1] - x - 1, a.shape[0] - y - 1, u, v, q.shape[1] - u - 1, q.shape[0] - v - 1) < 10:
            continue
        if a[y - 6:y + 7, x - 6:x + 7, 3].min() < 255 or q[v - 6:v + 7, u - 6:u + 7, 3].min() < 255:
            continue
        used.add(grid)
        out.append((x, y, u, v))
    return out


def med(am, x, y):
    return np.median(am[y - 6:y + 7, x - 6:x + 7, :3].reshape(-1, 3), axis=0)


def err(left, right):
    y = left @ WEIGHTS
    z = right @ WEIGHTS
    chroma = (left - y[:, None]) - (right - z[:, None])
    return [round(float(np.abs(x).mean()), 3) for x in (y - z, chroma, left - right)]


def holes(alpha):
    """Transparent pixels strictly inside the opaque content (4-connected flood
    fill of the background from the border)."""
    opaque = (alpha > 253).astype(np.uint8)
    h, w = opaque.shape
    reach = opaque.copy()
    ff = np.zeros((h + 2, w + 2), np.uint8)
    for x in range(w):
        for y in (0, h - 1):
            if reach[y, x] == 0 and ff[y + 1, x + 1] == 0:
                cv2.floodFill(reach, ff, (x, y), 1)
    for y in range(h):
        for x in (0, w - 1):
            if reach[y, x] == 0 and ff[y + 1, x + 1] == 0:
                cv2.floodFill(reach, ff, (x, y), 1)
    background = (reach == 1) & (opaque == 0)
    transparent = opaque == 0
    return {'transparent_fraction': round(float(transparent.mean()), 6),
            'enclosed_hole_pixels': int((transparent & ~background).sum())}


def pcts(v, q):
    return [round(float(x), 3) for x in np.percentile(v, q)]


def similarity(pairs):
    a = np.float32([[x, y] for x, y, _, _ in pairs])
    b = np.float32([[u, v] for _, _, u, v in pairs])
    matrix, inliers = cv2.estimateAffinePartial2D(a, b, method=cv2.RANSAC, ransacReprojThreshold=12.0,
                                                  maxIters=5000, confidence=0.995)
    if matrix is None:
        return None
    keep = inliers.ravel().astype(bool)
    scale = float(np.hypot(matrix[0, 0], matrix[0, 1]))
    angle = float(np.degrees(np.arctan2(matrix[1, 0], matrix[0, 0])))
    moved = (matrix[:, :2] @ a[keep].T).T + matrix[:, 2]
    residual = np.hypot(*(moved - b[keep]).T)
    return {'rotation_deg': round(angle, 3), 'scale': round(scale, 4),
            'inlier_fraction': round(float(keep.mean()), 3), 'residual_px_median_p90': pcts(residual, [50, 90])}


def sky_mask(rgb):
    rgb = rgb.astype(np.float32)
    luma = cv2.GaussianBlur(rgb @ WEIGHTS, (0, 0), 3)
    blue = cv2.GaussianBlur(rgb[..., 2] - rgb[..., 0], (0, 0), 3)
    local = cv2.GaussianBlur(luma, (0, 0), 6)
    variance = np.maximum(cv2.GaussianBlur(luma * luma, (0, 0), 6) - local * local, 0)
    return ((blue > 12) & (luma > 110) & (variance < 16)).astype(np.uint8)


def sky_step(rgb):
    mask = cv2.erode(sky_mask(rgb), np.ones((9, 9), np.uint8)) > 0
    if mask.sum() < 20000:
        return None
    luma = rgb.astype(np.float32) @ WEIGHTS
    step = np.abs(np.diff(luma, axis=1))
    step[~mask[:, :-1]] = 0
    return {'sky_pixels': int(mask.sum()), 'p99': round(float(np.percentile(step[mask[:, :-1]], 99)), 3),
            'p999': round(float(np.percentile(step[mask[:, :-1]], 99.9)), 3), 'max': round(float(step.max()), 3)}


def measure(case, png, ref):
    images = [srgb(p) for p in (png, ref)]
    a, q = [thumb(z, (1450, 1080)) for z in images]
    pairs = match(a, q)
    out = {'case': case, 'panobella_png': str(png), 'reference': str(ref),
           'panobella_size': list(images[0].size), 'reference_size': list(images[1].size)}
    if len(pairs) < 12:
        out['registration'] = {'matched_patches': len(pairs), 'note': 'too few matches to register'}
        return out, None
    sim = similarity(pairs)
    xy = np.float32([[x, y] for x, y, _, _ in pairs])
    uv = np.float32([[u, v] for _, _, u, v in pairs])
    am = np.array([med(a, x, y) for x, y, _, _ in pairs])
    qm = np.array([med(q, u, v) for _, _, u, v in pairs])
    signed = am - qm

    def patch_contrast(im, pts):
        return np.array([np.std(im[y - 6:y + 7, x - 6:x + 7, :3] @ WEIGHTS) for x, y in pts])
    ca = patch_contrast(a, [(x, y) for x, y, _, _ in pairs])
    cq = patch_contrast(q, [(u, v) for _, _, u, v in pairs])
    matrix, _ = cv2.estimateAffinePartial2D(xy, uv, method=cv2.LMEDS)
    if matrix is None:
        matrix, _ = cv2.estimateAffinePartial2D(xy, uv, method=cv2.RANSAC, ransacReprojThreshold=12.0)
    opaque_a = (a[..., 3] > 250).astype(np.float32)
    opaque_q = (q[..., 3] > 250).astype(np.float32)
    warped = cv2.warpAffine(opaque_a, matrix, (q.shape[1], q.shape[0]), flags=cv2.INTER_NEAREST)
    covered = float((warped * opaque_q).sum() / max(opaque_q.sum(), 1))
    extra = float(((warped > 0) & (opaque_q == 0)).sum() / max((warped > 0).sum(), 1))
    an = np.asarray(images[0])
    hole = holes(an[..., 3])
    out.update({
        'registration': {'matched_patches': len(pairs), **sim},
        'framing': {'reference_content_covered': round(covered, 4), 'panobella_content_outside_reference': round(extra, 4),
                    'relative_scale': sim['scale']},
        'exposure_white_balance': {'signed_luma_mean': round(float(((am - qm) @ WEIGHTS).mean()), 3),
                                   'signed_rgb_mean': [round(float(v), 3) for v in signed.mean(0)],
                                   'signed_red_minus_blue': round(float((signed[:, 0] - signed[:, 2]).mean()), 3),
                                   'abs_error_luma_chroma_rgb': err(am, qm)},
        'fine_structure': {'contrast_ratio': round(float(np.median(ca) / max(np.median(cq), 1e-6)), 3)},
        'alpha': hole,
        'sky': {'panobella': sky_step(an[..., :3]), 'reference': sky_step(np.asarray(images[1].convert('RGB')))},
    })
    return out, (a, q)


def board(case, out, images, path):
    b = Image.new('RGB', (1500, 600), '#171a1e')
    dr = ImageDraw.Draw(b)
    for i, (name, im) in enumerate(zip(('Panobella', 'PTGui reference'), images)):
        x = i * 500 + 10
        dr.text((x, 8), f'{case} · {name}', fill='white')
        t = Image.fromarray(im)
        t.thumbnail((480, 440), Image.Resampling.LANCZOS)
        b.paste(t, (x, 30), t.getchannel('A'))
    r = out.get('registration', {})
    if 'rotation_deg' in r:
        lines = [f"rotation {r['rotation_deg']} deg, scale {r['scale']}, residual p50/p90 {r['residual_px_median_p90']} px",
                 f"PTGui content covered {out['framing']['reference_content_covered']:.1%}, "
                 f"outside {out['framing']['panobella_content_outside_reference']:.1%}",
                 f"signed luma {out['exposure_white_balance']['signed_luma_mean']}, "
                 f"R-B {out['exposure_white_balance']['signed_red_minus_blue']}",
                 f"contrast ratio {out['fine_structure']['contrast_ratio']}, holes {out['alpha']['enclosed_hole_pixels']}"]
    else:
        lines = ['not registered']
    for k, line in enumerate(lines):
        dr.text((1010, 40 + k * 22), line[:70], fill='white')
    b.save(path, quality=92)


def row(case, v, old=None):
    r, f, e = (v.get(k) or {} for k in ('registration', 'framing', 'exposure_white_balance'))
    sk = (v.get('sky') or {}).get('panobella') or {}
    res = r.get('residual_px_median_p90')
    o = (old or {}).get('registration', {}).get('residual_px_median_p90') if old else None
    of = (old or {}).get('framing', {}).get('reference_content_covered') if old else None
    cell = lambda x, fmt: 'n/a' if x is None else format(x, fmt)
    return (f"{case:15} {cell(r.get('matched_patches'), '>5')} {cell(r.get('rotation_deg'), '>6.2f')} "
            f"{cell(r.get('scale'), '>6.3f')} {('/'.join(map(str, res)) if res else 'n/a'):>12} "
            f"{('/'.join(map(str, o)) if o else ''):>12} {cell(f.get('reference_content_covered'), '>6.3f')} "
            f"{cell(of, '>6.3f') if of is not None else '':>6} {cell(f.get('panobella_content_outside_reference'), '>7.4f')} "
            f"{cell(e.get('signed_luma_mean'), '>6.2f')} {cell((v.get('fine_structure') or {}).get('contrast_ratio'), '>6.3f')} "
            f"{cell((v.get('alpha') or {}).get('enclosed_hole_pixels'), '>5')} {cell(sk.get('p999'), '>6.2f')}")


def main():
    repo = Path(__file__).resolve().parents[3]
    ap = argparse.ArgumentParser()
    ap.add_argument('--corpus', type=Path, default=repo / 'corpus')
    ap.add_argument('--case', action='append', default=[])
    ap.add_argument('--render', default='golden',
                    help="'golden' (default) or 'run:<corpus runs dir>' for renders kept by `corpus run --keep`")
    ap.add_argument('--out', type=Path)
    ap.add_argument('--compare', type=Path, help='an earlier scorecard.json to show residual/coverage next to')
    args = ap.parse_args()
    manifest = json.loads((args.corpus / 'manifest.json').read_text())
    old = json.loads(args.compare.read_text()) if args.compare else {}
    dest = args.out or args.corpus / 'runs' / 'ptgui-scorecard'
    dest.mkdir(parents=True, exist_ok=True)
    result = {}
    print(f"{'case':15} {'patch':>5} {'rot':>6} {'scale':>6} {'resid p50/p90':>12} {'(before)':>12} "
          f"{'cover':>6} {'(bef)':>6} {'outside':>7} {'luma':>6} {'contr':>6} {'holes':>5} {'sky999':>6}")
    for c in manifest['cases']:
        if args.case and c['id'] not in args.case:
            continue
        d = args.corpus / 'cases' / c['id']
        ref = next((d / r['file'] for r in c.get('references', []) if r['kind'] == 'ptgui'), None)
        if args.render == 'golden':
            png = d / c['golden']['file'] if c.get('golden') else None
        else:
            png = Path(args.render.split(':', 1)[1]) / c['id'] / 'pano.png'
        if not ref or not png or not png.exists():
            print(f"{c['id']:15} skipped (no render or no PTGui reference)")
            continue
        try:
            out, ctx = measure(c['id'], png, ref)
        except Exception as error:  # record, never hide a failing case
            result[c['id']] = {'error': repr(error)}
            print(c['id'], 'ERROR', repr(error), flush=True)
            continue
        result[c['id']] = out
        if ctx:
            board(c['id'], out, ctx, dest / f"{c['id']}.jpg")
        print(row(c['id'], out, old.get(c['id'])), flush=True)
    (dest / 'scorecard.json').write_text(json.dumps(result, indent=1) + '\n')
    print('boards + scorecard.json:', dest)


if __name__ == '__main__':
    main()
