#!/usr/bin/env python3
"""Brightness and color steps in the smooth parts of a panorama.

A step is what remains between two neighbouring boxes after the slope on both
sides of them is taken off, in 8-bit levels. Boxes of two sizes tell a short
step from one that is spread out: a step that only the wide boxes see is a soft
band. Only places where all boxes are smooth count (sky, haze, still water).

    sky_steps.py panorama.png [more.png ...] [--seams seam_labels.tif]

With `--seams` (written by `export --bundle pro`) the steps on the seams are
listed beside those of all other smooth places, which show how much the sky
itself varies. Without it all smooth places count, which suits panoramas of
other programs. Needs Pillow, numpy and scipy.
"""
import argparse

import numpy as np
from PIL import Image
from scipy.ndimage import binary_dilation, gaussian_filter, maximum_filter, uniform_filter

Image.MAX_IMAGE_PIXELS = None
WIDTH = 2048  # every panorama is compared at this width


def load(path):
    image = Image.open(path)
    alpha = image.getchannel('A') if image.mode in ('RGBA', 'LA') else None
    image = image.convert('RGB')
    size = (WIDTH, round(image.height * WIDTH / image.width))
    rgb = np.asarray(image.resize(size, Image.BOX), dtype=np.float32)
    covered = rgb.max(2) > 8
    if alpha is not None:
        covered &= np.asarray(alpha.resize(size, Image.BOX)) > 254
    return rgb, covered


def smooth_places(rgb, covered):
    """Pixels whose surroundings hold no texture, nor clipped white."""
    grey = rgb.mean(2)
    fine = grey - gaussian_filter(grey, 4)
    rough = np.sqrt(uniform_filter(fine * fine, 9).clip(0)) > 1.2
    return ~binary_dilation(rough | ~covered | (grey > 250), iterations=3)


def steps(channel, smooth, axis, scale):
    """Step across each pixel along `axis`, NaN where a box is not smooth."""
    along, wide, gap = 16 * scale, 20 * scale, 8 * scale
    size = [along, along]
    size[axis] = wide
    mean = uniform_filter(channel, size)
    full = uniform_filter(smooth.astype(np.float32), size) > 0.98
    near, far = gap + wide // 2, gap + wide + wide // 2
    box = {d: (np.roll(mean, -d, axis), np.roll(full, -d, axis)) for d in (-far, -near, near, far)}
    slope = (box[-near][0] - box[-far][0] + box[far][0] - box[near][0]) / 2 / wide
    out = box[near][0] - box[-near][0] - slope * 2 * near
    for _, ok in box.values():
        out[~ok] = np.nan
    edge = [slice(None)] * 2
    for edge[axis] in (slice(0, far + wide), slice(-far - wide, None)):
        out[tuple(edge)] = np.nan
    return out


def seams_across(path, shape, axis):
    labels = Image.open(path)
    labels = np.asarray(labels.resize((shape[1], shape[0]), Image.NEAREST)).astype(np.int32)
    change = np.zeros(shape, bool)
    lower, upper = [slice(None)] * 2, [slice(None)] * 2
    lower[axis], upper[axis] = slice(0, -1), slice(1, None)
    change[tuple(lower)] = labels[tuple(lower)] != labels[tuple(upper)]
    return change, maximum_filter(change, 49)


def summary(values):
    if len(values) < 30:
        return '      too few places   '
    q = np.quantile(np.abs(values), [0.5, 0.9, 0.98])
    return ' '.join(f'{v:6.2f}' for v in q) + f' n={len(values):6d}'


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('panorama', nargs='+')
    parser.add_argument('--seams')
    args = parser.parse_args()
    for path in args.panorama:
        rgb, covered = load(path)
        smooth = smooth_places(rgb, covered)
        print(f'{path}: {smooth.mean():.0%} smooth; |step| in levels: median, 90 %, 98 %')
        for name, channel in (('brightness', rgb.mean(2)), ('red - blue', rgb[..., 0] - rgb[..., 2])):
            for scale in (1, 2):
                here, elsewhere = [], []
                for axis in (0, 1):
                    step = steps(channel, smooth, axis, scale)
                    known = np.isfinite(step)
                    if args.seams:
                        change, around = seams_across(args.seams, step.shape, axis)
                        here.append(step[known & change])
                        elsewhere.append(step[known & ~around])
                    else:
                        elsewhere.append(step[known])
                px = f'{16 * scale * 100 / WIDTH:.1f} % of width'
                line = f'  {name} within {px}: '
                if args.seams:
                    line += f'seams {summary(np.concatenate(here))} | '
                print(line + f'elsewhere {summary(np.concatenate(elsewhere))}')


if __name__ == '__main__':
    main()
