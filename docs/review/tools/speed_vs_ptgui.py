#!/usr/bin/env python3
"""Time cold stitches of corpus cases: AuraStitch `export` against PTGui.

PTGui stitches our own geometry at our output size: each case is written with
`export-ptgui` and run through `-stitchnogui`. Runs alternate between the two
programs so that drift of the machine hits both, and the medians count.

A PTGui run only counts when its picture resembles our golden: PTGui exits 0
and writes gradient placeholders for projects it cannot really read.

    speed_vs_ptgui.py --work <scratch dir> [--case Slovenia ...] [--reps 3]

Needs Pillow and numpy. Run it on a quiet machine, never next to a build.
"""
import argparse
import json
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import time

import numpy as np
from PIL import Image

Image.MAX_IMAGE_PIXELS = None
REPO = Path(__file__).resolve().parents[3]
CASES = REPO / 'corpus' / 'cases'
PTGUI = Path('/Applications/PTGui.app/Contents/MacOS/PTGui')
MIN_CORRELATION = 0.6


def timed(argv, timeout):
    start = time.perf_counter()
    run = subprocess.run([str(a) for a in argv], capture_output=True, text=True, timeout=timeout)
    wall = time.perf_counter() - start
    if run.returncode != 0:
        raise RuntimeError(f'{argv[0]} exited {run.returncode}: {run.stderr[-400:]}')
    return wall


def thumbnail(path):
    with Image.open(path) as image:
        size = image.size
        gray = np.asarray(image.convert('L').resize((256, 256)), dtype=np.float64)
    return size, gray


def correlation(a, b):
    a, b = a - a.mean(), b - b.mean()
    scale = np.sqrt((a * a).sum() * (b * b).sum())
    return float((a * b).sum() / scale) if scale > 0 else 0.0


def measure(case, args):
    project = CASES / case / 'project.aurastitch.json'
    work = args.work / case
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    pts, theirs, ours, cache = (work / n for n in ('case.pts', 'ptgui.tif', 'ours.png', 'cache'))
    timed([args.cli, 'export-ptgui', '--project', project, '--out', pts,
           '--panorama-file', theirs], args.timeout)
    result = {'case': case, 'ours_s': [], 'ptgui_s': []}
    try:
        for _ in range(args.reps):
            theirs.unlink(missing_ok=True)
            result['ptgui_s'].append(timed([PTGUI, '-stitchnogui', pts], args.timeout))
            shutil.rmtree(cache, ignore_errors=True)
            result['ours_s'].append(timed(
                [args.cli, 'export', '--format', 'png', '--project', project,
                 '--out', ours, '--cache-dir', cache], args.timeout))
        result['ptgui_size'], picture = thumbnail(theirs)
        result['ours_size'], _ = thumbnail(ours)
        _, golden = thumbnail(CASES / case / 'golden' / 'aurastitch.png')
        result['correlation'] = correlation(picture, golden)
        result['valid'] = result['correlation'] >= MIN_CORRELATION
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--work', type=Path, required=True)
    parser.add_argument('--case', action='append', help='default: every active case')
    parser.add_argument('--reps', type=int, default=3)
    parser.add_argument('--timeout', type=float, default=180)
    parser.add_argument('--cli', type=Path, default=REPO / 'target/release/aurastitch-cli')
    parser.add_argument('--out', type=Path, help='write the results as JSON')
    args = parser.parse_args()
    args.work = args.work.resolve()
    manifest = json.loads((REPO / 'corpus' / 'manifest.json').read_text())
    cases = args.case or [c['id'] for c in manifest['cases']]
    results, failed = [], False
    for case in cases:
        try:
            row = measure(case, args)
        except (RuntimeError, OSError, subprocess.TimeoutExpired) as error:
            print(f'{case:20s} FAILED {error}', flush=True)
            failed = True
            continue
        results.append(row)
        ours, theirs = (statistics.median(row[k]) for k in ('ours_s', 'ptgui_s'))
        print(f'{case:20s} ours {ours:6.2f}  PTGui {theirs:6.2f}  ratio {ours / theirs:5.2f}'
              f'  ours {min(row["ours_s"]):.2f}-{max(row["ours_s"]):.2f}'
              f'  PTGui {min(row["ptgui_s"]):.2f}-{max(row["ptgui_s"]):.2f}'
              f'  {row["ours_size"]} {row["ptgui_size"]}'
              f'{"" if row["valid"] else "  INVALID PTGui picture"}', flush=True)
        failed |= not row['valid']
    if args.out:
        args.out.write_text(json.dumps(results, indent=2) + '\n')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
