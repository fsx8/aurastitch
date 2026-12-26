#!/usr/bin/env python3
"""Fast end-to-end check of benchmark recording, warm cache and timeout."""
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

helper = Path(__file__).with_name('benchmark.py')
with tempfile.TemporaryDirectory(prefix='aurastitch-benchmark-check-') as tmp:
    root = Path(tmp)
    # Output encodes whether this pair's cache was already populated.
    work = ('import pathlib,sys; c=pathlib.Path(sys.argv[1])/"marker"; '
            'pathlib.Path(sys.argv[2]).write_text("warm" if c.exists() else "cold"); c.touch()')
    subprocess.run([sys.executable, str(helper), '--run-dir', str(root / 'ok'),
                    '--input', str(helper), '--repeats', '2', '--timeout', '3', '--',
                    sys.executable, '-c', work, '{cache}', '{output}'], check=True)
    result = json.loads((root / 'ok/results.json').read_text())
    assert result['complete'] and len(result['runs']) == 4
    assert all(v['unchanged'] for v in result['input_verification'])
    for i in (1, 2):
        pair = root / f'ok/pair-{i:02d}'
        assert (pair / 'cold/output.png').read_text() == 'cold'
        assert (pair / 'warm/output.png').read_text() == 'warm'
        assert (pair / 'cold/stderr.log').exists() and (pair / 'warm/stdout.log').exists()
    assert result['runs'][0]['output']['sha256'] == result['runs'][2]['output']['sha256']
    failed = subprocess.run([sys.executable, str(helper), '--run-dir', str(root / 'timeout'),
                             '--repeats', '1', '--timeout', '.2', '--', sys.executable,
                             '-c', 'import time;time.sleep(5)', '{cache}', '{output}'])
    failure = json.loads((root / 'timeout/results.json').read_text())
    assert failed.returncode != 0 and not failure['complete'] and failure['runs'][0]['timed_out']
    capped = subprocess.run([sys.executable, str(helper), '--run-dir', str(root / 'cap'),
                             '--repeats', '1', '--sample-interval', '.05', '--max-run-bytes', '128', '--',
                             sys.executable, '-c', 'import pathlib,sys,time;pathlib.Path(sys.argv[2]).write_bytes(b"x"*1024);time.sleep(5)',
                             '{cache}', '{output}'])
    cap_result = json.loads((root / 'cap/results.json').read_text())
    assert capped.returncode != 0 and cap_result['runs'][0]['resource_limit']
    for option, value in (('--timeout', 'nan'), ('--sample-interval', 'inf'),
                          ('--output-name', ''), ('--output-name', '../escape')):
        invalid = subprocess.run([sys.executable, str(helper), '--run-dir', str(root / 'invalid'),
                                  option, value, '--', sys.executable, '-c', 'pass', '{cache}', '{output}'],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        assert invalid.returncode != 0 and not (root / 'invalid').exists()
    pidfile = root / 'child-pid'
    command = ('import os,pathlib,sys,time;pathlib.Path(sys.argv[1]).write_text(str(os.getpid()));time.sleep(30)')
    parent = subprocess.Popen([sys.executable, str(helper), '--run-dir', str(root / 'interrupt'), '--',
                               sys.executable, '-c', command, str(pidfile), '{cache}', '{output}'],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        deadline = time.monotonic() + 5
        while not pidfile.exists() and time.monotonic() < deadline:
            time.sleep(.02)
        assert pidfile.exists()
        child_pid = int(pidfile.read_text())
        parent.send_signal(signal.SIGINT)
        parent.wait(timeout=5)
        try:
            os.kill(child_pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError('interrupted child still exists')
    finally:
        if parent.poll() is None:
            parent.kill()
            parent.wait()
print('benchmark self-check passed')
