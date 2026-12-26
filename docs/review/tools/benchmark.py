#!/usr/bin/env python3
"""Run bounded cold/warm command pairs. Artifacts are local and never removed."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import signal
import statistics
import subprocess
import sys
import threading
import time


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def identity(path):
    path = path.resolve(strict=True)
    if not path.is_file():
        raise ValueError(f'not a regular file: {path}')
    return {'path': str(path), 'bytes': path.stat().st_size, 'sha256': digest(path)}


def tree_bytes(path):
    total = 0
    for root, _, files in os.walk(path, followlinks=False):
        for name in files:
            try:
                item = Path(root) / name
                if not item.is_symlink():
                    total += item.stat().st_size
            except FileNotFoundError:
                pass  # Files may disappear between listing and stat during the run.
    return total


def launch(argv, run_dir, timeout, interval, max_run_bytes, min_free_bytes):
    peak = [tree_bytes(run_dir)]
    stop = threading.Event()
    limit = [None]

    def check_limits():
        peak[0] = max(peak[0], tree_bytes(run_dir))
        if max_run_bytes is not None and peak[0] > max_run_bytes:
            limit[0] = 'run directory exceeded byte limit'
        elif min_free_bytes is not None and shutil.disk_usage(run_dir).free < min_free_bytes:
            limit[0] = 'filesystem free space fell below byte limit'

    def sample():
        while not stop.wait(interval):
            check_limits()

    check_limits()
    if limit[0]:
        raise OSError(limit[0])

    thread = threading.Thread(target=sample, daemon=True)
    thread.start()
    start = time.monotonic()
    timed_out = False
    proc = None
    reaped = False
    try:
        with (run_dir / 'stdout.log').open('wb') as out, (run_dir / 'stderr.log').open('wb') as err:
            proc = subprocess.Popen(argv, stdout=out, stderr=err, start_new_session=True)
            while True:
                pid, status, usage = os.wait4(proc.pid, os.WNOHANG)
                if pid:
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    reaped = True
                    break
                if time.monotonic() - start >= timeout or limit[0]:
                    timed_out = not bool(limit[0])
                    try:
                        os.killpg(proc.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    _, status, usage = os.wait4(proc.pid, 0)
                    proc.returncode = os.waitstatus_to_exitcode(status)
                    reaped = True
                    break
                time.sleep(min(.05, timeout / 10))
    finally:
        if proc is not None and not reaped:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                _, status, _ = os.wait4(proc.pid, 0)
                proc.returncode = os.waitstatus_to_exitcode(status)
            except ChildProcessError:
                pass
        stop.set()
        thread.join()
    elapsed = time.monotonic() - start
    check_limits()
    # Darwin reports bytes, Linux reports KiB. Other platforms are intentionally unsupported.
    rss = usage.ru_maxrss * (1024 if sys.platform.startswith('linux') else 1)
    return {'argv': argv, 'exit_code': proc.returncode, 'timed_out': timed_out,
            'resource_limit': limit[0],
            'wall_seconds': elapsed, 'peak_rss_bytes': rss,
            'sampled_peak_run_dir_bytes': peak[0], 'ending_run_dir_bytes': tree_bytes(run_dir)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--run-dir', required=True, type=Path, help='new, empty-to-create directory for all artifacts')
    parser.add_argument('--input', action='append', default=[], type=Path, help='source, project, binary, or sidecar to hash; repeat')
    parser.add_argument('--repeats', type=int, default=3, choices=range(1, 21), metavar='1..20')
    parser.add_argument('--timeout', type=float, default=600, help='seconds per invocation')
    parser.add_argument('--sample-interval', type=float, default=.5, help='disk sampling interval in seconds')
    parser.add_argument('--max-run-bytes', type=int, help='stop when sampled pair directory size exceeds this')
    parser.add_argument('--min-free-bytes', type=int, help='stop when sampled filesystem free space falls below this')
    parser.add_argument('--output-name', default='output.png', help='filename within each run directory')
    parser.add_argument('--baseline', type=Path, help='prior results.json for median ratios; confirm comparability separately')
    parser.add_argument('command', nargs=argparse.REMAINDER, help='after --, argv with {cache} and {output} placeholders')
    args = parser.parse_args()
    command = args.command[1:] if args.command[:1] == ['--'] else args.command
    if not command or not any('{cache}' in a for a in command) or not any('{output}' in a for a in command):
        parser.error('command must include both {cache} and {output} placeholders')
    if not math.isfinite(args.timeout) or not math.isfinite(args.sample_interval) or args.timeout <= 0 or args.sample_interval < .05:
        parser.error('timeout must be positive and sampling interval at least 0.05 seconds')
    if any(value is not None and value <= 0 for value in (args.max_run_bytes, args.min_free_bytes)):
        parser.error('resource limits must be positive byte counts')
    if not args.output_name or '\\' in args.output_name or Path(args.output_name).name != args.output_name or args.output_name in ('.', '..'):
        parser.error('output-name must be a filename, not a path')
    if sys.platform != 'darwin' and not sys.platform.startswith('linux'):
        parser.error('peak RSS units are supported only on macOS and Linux')
    try:
        inputs = [identity(p) for p in args.input]
        executable = shutil.which(command[0])
        exe = identity(Path(executable)) if executable else None
        baseline = json.loads(args.baseline.read_text()) if args.baseline else None
        if baseline is not None and baseline.get('schema') != 'aurastitch-local-benchmark-v1':
            raise ValueError('baseline has an unsupported schema')
        args.run_dir.mkdir(parents=True, exist_ok=False)
    except (OSError, ValueError) as exc:
        parser.error(str(exc))
    root = args.run_dir.resolve()
    result = {'schema': 'aurastitch-local-benchmark-v1', 'host': platform.platform(),
              'inputs': inputs, 'executable': exe, 'command_template': command,
              'repeats': args.repeats, 'timeout_seconds': args.timeout,
              'disk_sample_interval_seconds': args.sample_interval,
              'max_run_bytes': args.max_run_bytes, 'min_free_bytes': args.min_free_bytes,
              'environment': {name: os.environ.get(name) for name in ('RAYON_NUM_THREADS', 'RUST_LOG')},
              'rss_scope': 'wait4 child max RSS, OS semantics; not concurrent process-tree RSS',
              'cold_definition': 'new application cache and process; OS page cache not flushed',
              'runs': []}
    result_path = root / 'results.json'

    def save():
        result_path.write_text(json.dumps(result, indent=2) + '\n')

    failed = False
    for index in range(args.repeats):
        pair = root / f'pair-{index + 1:02d}'
        pair.mkdir()
        cache = pair / 'cache'
        cache.mkdir()
        for phase in ('cold', 'warm'):
            run = pair / phase
            run.mkdir()
            output = run / args.output_name
            argv = [arg.replace('{cache}', str(cache)).replace('{output}', str(output)) for arg in command]
            try:
                record = launch(argv, pair, args.timeout, args.sample_interval, args.max_run_bytes, args.min_free_bytes)
                # Store each invocation's log separately, retaining shared cache under pair.
                (pair / 'stdout.log').rename(run / 'stdout.log')
                (pair / 'stderr.log').rename(run / 'stderr.log')
                record.update({'pair': index + 1, 'phase': phase,
                               'output': identity(output) if output.is_file() else None,
                               'cache_bytes_after': tree_bytes(cache)})
            except OSError as exc:
                record = {'pair': index + 1, 'phase': phase, 'error': str(exc)}
            result['runs'].append(record)
            save()
            if record.get('exit_code') != 0 or record.get('resource_limit') or record.get('output') is None:
                failed = True
                break
        if failed:
            break
    result['input_verification'] = []
    for before in inputs:
        try:
            after = identity(Path(before['path']))
            result['input_verification'].append({'path': before['path'], 'unchanged': before == after})
        except OSError:
            result['input_verification'].append({'path': before['path'], 'unchanged': False})
    if not all(x['unchanged'] for x in result['input_verification']):
        failed = True
    result['medians_seconds'] = {phase: statistics.median(r['wall_seconds'] for r in result['runs'] if r.get('phase') == phase and r.get('exit_code') == 0) for phase in ('cold', 'warm') if any(r.get('phase') == phase and r.get('exit_code') == 0 for r in result['runs'])}
    if args.baseline:
        result['baseline'] = {'path': str(args.baseline.resolve()), 'sha256': digest(args.baseline),
                              'median_ratio_current_over_baseline': {p: v / baseline['medians_seconds'][p] for p, v in result['medians_seconds'].items() if baseline.get('medians_seconds', {}).get(p, 0) > 0},
                              'comparability': 'not automatically verified; inspect inputs, host, settings and cache policy'}
    result['complete'] = not failed and len(result['runs']) == 2 * args.repeats
    save()
    print(result_path)
    return 0 if result['complete'] else 1


if __name__ == '__main__':
    sys.exit(main())
