#!/usr/bin/env python3
"""Compare AT08 bounded service, timer and lifecycle traces in isolated builds."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
MACHINE = HERE.parent
ANKA = MACHINE.parent.parent / 'anka'
QEMU = ANKA.parent / 'anka-qemu/build/standalone/out/qemu-system-anka64'
# Independently specified service sequences. X is unrelated work, A/B
# add distinct amounts, and ! is a revoked B with no operand effect.
PLANS = ('XXXXXXXXAB', 'XAB', 'XBXXA', 'XA!')


def expected(g):
    mode = (g - 1) % 4
    tick = a = b = word = traffic = data = 0
    pending, valid = 11, 1

    def row(event, ident=0, eligible=0, winner=0, old=0):
        request = 100*g + ident if ident else 0
        return ' '.join(map(str, (g, mode, tick, event, request, eligible, winner,
                                  pending, bin(pending).count('1'), valid, a, b,
                                  word, traffic, data, old, g)))

    yield row('close')
    if mode == 2:
        yield row('irq', 1)
    for action in PLANS[mode]:
        if mode == 2 and tick == 4:
            yield row('return', 1)
        cpu = 2 if mode == 2 and tick < 4 else 3
        eligible = 4 | (pending & cpu)
        tick += 1
        bit = {'X': 4, 'A': 1, 'B': 2, '!': 2}[action]
        a += bool(eligible & 1 and bit != 1)
        b += bool(eligible & 2 and bit != 2)
        if action == 'X':
            traffic += 1
            yield row('other', 10+traffic, eligible, 4)
        else:
            old = word
            pending -= bit
            if action == '!':
                yield row('fault', bit, eligible, bit)
            else:
                word += bit
                yield row('commit', bit, eligible, bit, old)
                if mode == 3:
                    valid = 0
                    yield row('revoke')
    yield row('cancel', 8)
    for _ in range(5):
        tick += 1
        traffic += 1
        yield row('blocked', 10+traffic, 4, 4)
    pending = 0
    data = 77 if g % 2 else 0
    yield row('complete' if data else 'confirm', 8, 0, 8)
    valid = data = word = 0
    yield row('scrub')
    yield row('stale', 8)


def verify(lines):
    wanted = [s for g in range(1, 65) for s in expected(g)]
    if len(lines) != len(wanted):
        raise ValueError(f'{len(lines)} events, expected {len(wanted)}')
    for i, (actual, spec) in enumerate(zip(lines, wanted), 1):
        if actual != spec:
            raise ValueError(f'event {i}: expected {spec}, got {actual}')


def controls(lines):
    for event, field in [('close', 7), ('other', 4), ('commit', 12), ('return', 3),
                         ('blocked', 8), ('complete', 14), ('fault', 12),
                         ('confirm', 14), ('scrub', 12), ('stale', 16)]:
        bad = lines.copy()
        i = next(i for i, s in enumerate(lines) if s.split()[3] == event)
        parts = bad[i].split()
        parts[field] = '0' if parts[field] != '0' else '1'
        bad[i] = ' '.join(parts)
        try:
            verify(bad)
        except ValueError:
            continue
        raise ValueError(f'missed mutation in {event}')


def rust(tag, src, base, out):
    # Compile as an ignored unit test to reach private machine operations.
    # Leave both source trees and their Cargo target directories untouched.
    with tempfile.TemporaryDirectory() as tmp:
        tree = Path(tmp) / tag
        tree.mkdir()
        for name in ['Cargo.lock', 'Cargo.toml']:
            shutil.copy2(src/name, tree/name)
        shutil.copytree(src/'src', tree/'src')
        if tag == 'mcpur':
            for name in ('config', 'scripts', 'theories', 'userspace', 'docs', 'examples', 'LICENSE'):
                (tree/name).symlink_to(src/name)
        else:
            (tree/'evidence').symlink_to(src/'evidence')
            (tree.parent/'docs').symlink_to(src.parent/'docs')
        path = tree/base
        fixture = path.with_name('progress_fixture.rs')
        fixture.write_text((HERE/(tag+'.rs')).read_text() + '\n' + (HERE/'driver.rs').read_text())
        with path.open('a') as f:
            f.write('\n#[cfg(test)] mod progress_fixture { include!("progress_fixture.rs"); }\n')
        env = dict(os.environ, CARGO_TARGET_DIR=str(tree/'target'),
                   AT08_OUTPUT=str(out/(tag+'.trace')))
        with (out/(tag+'.log')).open('w') as log:
            subprocess.run(['cargo', 'test', '--locked', '--lib', 'pat08_progress',
                            '--', '--ignored', '--nocapture'], cwd=tree, env=env,
                           stdout=log, stderr=subprocess.STDOUT, timeout=600, check=True)


def standalone(exe, out):
    image = out/'progress.bin'
    store = (54 << 26) | (15 << 22) | (6 << 14) | (15 << 10) | (15 << 6) | 7
    image.write_bytes(struct.pack('<IIQQQ', store, 0xd901bfd7, 0, 0, 0))
    env = {k: v for k, v in os.environ.items() if not k.startswith('ANKA_')}
    env.update(ANKA_AT08='1', ANKA_AT08_PROGRESS='1')
    with (out/'qemu.log').open('w') as log:
        subprocess.run([exe, '-M', 'anka64-linked', '-cpu', 'anka64', '-accel',
                        'tcg', '-display', 'none', '-nodefaults', '-kernel', image],
                       env=env, stdout=log, stderr=subprocess.STDOUT, timeout=30, check=True)
    raw = (out/'qemu.log').read_text().splitlines()
    if [s for s in raw if not s.startswith('AT08P ')] != ['K4 0 e8000000'] * 16:
        raise ValueError('unexpected timer return trace')
    (out/'qemu.trace').write_text(''.join(s[6:]+'\n' for s in raw if s.startswith('AT08P ')))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('output', type=Path, help='new evidence directory')
    parser.add_argument('--anka', type=Path, default=ANKA)
    parser.add_argument('--qemu', type=Path, default=QEMU)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True)
    rust('mcpur', args.anka.resolve(), 'src/anka64/core/tests/protected_atomics.rs', out)
    rust('mcpur2', MACHINE, 'src/boot/entry/protected/at08.rs', out)
    standalone(args.qemu.resolve(), out)
    digests = {}
    for name in ['mcpur', 'mcpur2', 'qemu']:
        trace = (out/(name+'.trace')).read_bytes()
        lines = trace.decode().splitlines()
        verify(lines)
        digests[name] = hashlib.sha256(trace).hexdigest()
        print('PASS', name, len(lines), 'events')
    if len(set(digests.values())) != 1:
        raise ValueError('different normalized traces')
    controls(lines)
    report = dict(trace_sha256=digests, generations=64, events=len(lines),
                  negative_controls=10, candidate_max_bypass=2, baseline_prefix=8,
                  qemu_sha256=hashlib.sha256(args.qemu.read_bytes()).hexdigest(),
                  scope='bounded fixture arbitration only', production_progress_accepted=False)
    (out/'summary.json').write_text(json.dumps(report, indent=2)+'\n')
    print('PASS bounded replay and ten rejection controls')


if __name__ == '__main__':
    main()
