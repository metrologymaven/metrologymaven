#!/usr/bin/env python3
"""How often a wrong alignment has no doubt and a right one is called poor. README.md says how to read the figures."""
import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
from collections import Counter, defaultdict
from pathlib import Path

import numpy as np

import judge
import scans
from parts import nominal

HERE = Path(__file__).resolve().parent
BUNDLE = 12
COLUMNS = ['RIGHT', 'R:none', 'R:poor_fit', 'R:fits_another_way', 'R:weakly_held', 'R:fit_not_checked', 'R:covers_part',
           'between', 'WRONG', 'W:none', 'W:mild', 'W:poor_fit', 'W:fits_another_way', 'W:weakly_held',
           'W:fit_not_checked', 'W:covers_part', 'not_converged', 'refused', 'broken', 'panic']

def driver(checkout, work):
    """Builds the driver against the sources in `checkout`, in `work`, and gives the path of the program."""
    source = work / 'driver'
    shutil.copytree(HERE / 'driver', source, dirs_exist_ok=True, ignore=shutil.ignore_patterns('target'))
    toml = (source / 'Cargo.toml').read_text().replace('path = "../../..', f'path = "{checkout}')
    (source / 'Cargo.toml').write_text(toml)
    shutil.copy(checkout / 'Cargo.lock', source)  # the versions of the checkout
    env = os.environ | {'CARGO_TARGET_DIR': str(work / 'target')}
    subprocess.run(['cargo', 'build', '--release', '-j2'], cwd=source, env=env, check=True)
    return work / 'target/release/align-oracle-driver'

def write(folder, cases):
    """The files for the driver, which takes metres. Gives a digest of each scan."""
    digests = {}
    for part in {c.part for c in cases}:
        v, f = nominal(part)
        (v / 1000).astype('<f8').tofile(folder / f'{part}.v')
        f.astype('<u8').tofile(folder / f'{part}.f')
    with open(folder / 'list', 'w') as out:
        for c in cases:
            points = (c.points / 1000).astype('<f8').tobytes()
            (folder / f'{c.name}.p').write_bytes(points)
            if c.faces is not None:
                c.faces.astype('<u8').tofile(folder / f'{c.name}.f')
            digests[c.name] = hashlib.sha256(points + json.dumps(c.params, sort_keys=True).encode()).hexdigest()
            out.write(json.dumps({'name': c.name, 'part': c.part, 'search': c.search, 'params': c.params}) + '\n')
    return digests

def judged(case, answer):
    """The answer with the verdict, the error in mm and the codes of the doubts."""
    row = {'name': case.name, 'part': case.part, 'kind': case.kind, 'start': case.start, 'params': case.params, **answer}
    row['doubts'] = []
    for bad in ('panic', 'broken', 'refused'):
        if bad in answer:
            return row | {'verdict': bad}
    r, t = np.array(answer['r']), np.array(answer['t']) * 1000
    said = {w['code'] for w in answer['statement']['warnings']} | ({'fits_another_way'} if answer['another'] else set())
    row['doubts'] = sorted(said & judge.DOUBTS)
    row['error_mm'] = judge.error(case, r, t)
    row['verdict'] = judge.verdict(case, row['error_mm']) if answer['status'] == 'ok' else 'not_converged'
    if row['verdict'] == 'WRONG' and not row['doubts']:
        row['shown_by_scan'] = judge.shown_by_scan(case, r, t)
    if row['verdict'] == 'RIGHT' and 'fits_another_way' in row['doubts']:
        row['other_place'] = judge.other_place(case)
    return row

def run(names, program, work, workers):
    """Runs the cases in bundles, so that the files of a few only are there at a time, and shows how far it is."""
    rows, all_digests = [], hashlib.sha256()
    for k in range(0, len(names), BUNDLE):
        cases = {n: scans.build(n) for n in names[k:k + BUNDLE]}
        folder = Path(tempfile.mkdtemp(dir=work))
        digests = write(folder, cases.values())
        for n in cases:
            all_digests.update(f'{n} {digests[n]}\n'.encode())
        done = subprocess.run([program, folder, str(workers)], capture_output=True, text=True, check=True).stdout
        answers = {a['name']: a for a in map(json.loads, done.splitlines())}
        rows += [judged(cases[n], answers[n]) | {'scan_sha256': digests[n]} for n in cases]
        shutil.rmtree(folder)
        print(f'{len(rows)} of {len(names)}', flush=True)
    return rows, all_digests.hexdigest()

def table(rows, key):
    counts = defaultdict(Counter)
    for row in rows:
        c, v = counts[key(row)], row['verdict']
        c[v] += 1
        if v in ('RIGHT', 'WRONG'):
            c.update(f'{v[0]}:{d}' for d in row['doubts'] or ['none'])
            c['W:mild'] += v == 'WRONG' and bool(row['doubts']) and set(row['doubts']) <= judge.MILD
    shown = [c for c in COLUMNS if any(n[c] for n in counts.values())]
    print('\n||' + '|'.join(shown) + '|\n|---' + '|---' * len(shown) + '|')
    for k in sorted(counts):
        print(f'|{k}|' + '|'.join(str(counts[k][c]) for c in shown) + '|')

def report(rows):
    for key in (lambda r: 'all', lambda r: r['part'], lambda r: r['kind'], lambda r: r['start']):
        table(rows, key)
    line = '{name}  {error_mm:.3f} mm  {params}'.format_map
    print('\nWRONG without any doubt (* the scan itself does not show it):')
    for r in rows:
        if r['verdict'] == 'WRONG' and not r['doubts']:
            print(' ', line(r), '' if r['shown_by_scan'] else '*')
    print('\nRIGHT but poor_fit:')
    for r in rows:
        if r['verdict'] == 'RIGHT' and 'poor_fit' in r['doubts']:
            d = next(w for w in r['statement']['warnings'] if w['code'] == 'poor_fit')
            print(' ', line(r), {k: round(d[k], 6) for k in ('turned_part', 'far_part', 'rms_m') if k in d})
    print('\nRIGHT with fits_another_way where our own fit finds no other place:')
    print(' ', *[r['name'] for r in rows if r.get('other_place') is False])
    print('\nBroken or panicked:', *[(r['name'], r.get('broken')) for r in rows if r['verdict'] in ('broken', 'panic')])

def main():
    a = argparse.ArgumentParser(description=__doc__)
    a.add_argument('--list', choices=['broad', 'search', 'targeted', 'silent'], default='broad')
    a.add_argument('--seed', type=int, default=1, help='not used by the list silent')
    a.add_argument('--runs', type=int, default=100)
    a.add_argument('--case', help='one case only, by its name: part.seed.kind.start')
    a.add_argument('--checkout', type=Path, default=HERE.parents[1], help='the sources to measure')
    a.add_argument('--work', type=Path, required=True, help='a folder for the build and the scans, outside the repository')
    a.add_argument('--workers', type=int, default=2)
    a.add_argument('--out', type=Path, help='write every row there, as JSON lines')
    a.add_argument('--dry', action='store_true', help='only name the cases, with the digest of each scan')
    o = a.parse_args()
    names = [o.case] if o.case else scans.names(o.list, o.seed, o.runs)
    o.work.mkdir(parents=True, exist_ok=True)
    if o.dry:
        folder = Path(tempfile.mkdtemp(dir=o.work))
        for n in names:
            print(n, write(folder, [scans.build(n)])[n])
        return shutil.rmtree(folder)
    program, start = driver(o.checkout.resolve(), o.work.resolve()), time.time()
    rows, digest = run(names, program, o.work, o.workers)
    report(rows)
    print(f'\n{len(rows)} runs in {time.time() - start:.0f} s. Digest of the scans: {digest}')
    if o.out:
        o.out.write_text(''.join(json.dumps(r) + '\n' for r in rows))

if __name__ == '__main__':
    main()
