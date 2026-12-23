"""Made-up scans with a known true place, and the lists of cases.

A case is `part.seed.kind.start`, and everything about it follows from that name. The order of the random draws is part
of the definition: a changed order gives other scans under the same names.
"""
import csv
import zlib
from dataclasses import dataclass, field
from functools import lru_cache
from pathlib import Path

import numpy as np

import parts
from parts import PARTS, PITCHES, SHAFTS, TURNS, mesh, nominal, turn

KINDS = ['full', 'oneside', 'piece', 'lines', 'dent', 'warp', 'outliers', 'few', 'meshed', 'meshside']
STARTS = ['near', 'mid', 'half', 'quarter', 'shift', 'search']
NOISE = [.005, .02, .05]
TENS = ('targeted', 'clutter', 'leave', 'locks', 'faulty')  # the seed in a name is ten times that of the list, plus 0 to 9
P2P = {'metric': 'point_to_point'}

@dataclass
class Case:
    name: str
    part: str
    kind: str
    start: str
    points: np.ndarray  # where the scanner saw them, mm; seen = R @ place + t
    R: np.ndarray
    t: np.ndarray
    noise: float  # sigma, mm
    allow: float  # what a dent or a warp may pull a right fit off, mm
    params: dict = field(default_factory=dict)
    faces: np.ndarray | None = None
    mirrored: bool = False
    pairs: list | None = None  # picked points, seen and nominal, metres

    @property
    def search(self):
        return self.start == 'search'

    @property
    def places(self):
        return (self.points - self.t) @ self.R

@lru_cache(4)
def source(part):
    return mesh(part, parts.SCANNED)

@lru_cache(4)
def frame(part):
    """Size, diagonal and middle of the box around a part."""
    v = nominal(part)[0]
    size = np.ptp(v, 0)
    return size, np.linalg.norm(size), (v.min(0) + v.max(0)) / 2

def unit(v):
    return v / np.linalg.norm(v)

def sampled(v, f, n, r):
    """n points spread evenly over the surface, with the normals there."""
    a, b, c = v[f[:, 0]], v[f[:, 1]], v[f[:, 2]]
    w = np.cross(b - a, c - a)
    area = np.linalg.norm(w, axis=1)
    t = r.choice(len(f), n, p=area / area.sum())
    u, s = r.random((2, n))
    q, s = np.sqrt(u)[:, None], s[:, None]
    return (1 - q) * a[t] + q * (1 - s) * b[t] + q * s * c[t], (w / np.maximum(area, 1e-12)[:, None])[t]

def visible(p, normal, d):
    """What is seen from the direction d: faces turned to it, and nothing of the part in front (on a grid)."""
    uv = p @ np.linalg.svd(d[None])[2][1:].T
    h = np.ptp(p, 0).max() / 90
    k = np.floor((uv - uv.min(0)) / h).astype(int)
    k = k[:, 0] * 1000 + k[:, 1]
    z, c = p @ d, np.abs(normal @ d)
    top = np.full(k.max() + 1, -1e9)
    np.maximum.at(top, k, z)
    return (normal @ d > .15) & (z > top[k] - h * 1.5 * np.sqrt(np.maximum(0, 1 - c**2)) / np.maximum(c, .15) - h * .3)

def as_mesh(part, kind, r):
    """The vertices of a fine mesh, as a scanner that gives a mesh does, with its triangles."""
    v, f = mesh(part, 180, frame(part)[1] / 60)
    if kind == 'meshside':
        a, b, c = (v[f[:, k]] for k in range(3))
        n = np.cross(b - a, c - a)
        d = unit(np.array([.4 * r.normal(), .4 * r.normal(), 1.]))
        f = f[visible((a + b + c) / 3, n / np.maximum(np.linalg.norm(n, axis=1), 1e-12)[:, None], d)]
    used, f = np.unique(f, return_inverse=True)
    return v[used], f.reshape(-1, 3)

def mixed(part, seed, kind, start):
    """A case of the lists broad and search."""
    ki, si = KINDS.index(kind), STARTS.index(start)
    r = np.random.default_rng([seed, ki, list(PARTS).index(part)])
    size, long, middle = frame(part)
    noise, n = NOISE[(seed + ki) % 3] * parts.scale(part), int(r.choice([4000, 8000, 15000]))
    if kind == 'few':
        n = int(r.choice([150, 400, 800]))
    r.normal(size=3)
    allow, faces = 0., None
    if kind.startswith('mesh'):
        p, faces = as_mesh(part, kind, r)
    else:
        p, normal = sampled(*source(part), n * 12, r)
        if kind == 'oneside':
            d = [.2, .3 * r.normal(), 1] if part in SHAFTS else [r.normal() * .5, r.normal() * .5, 1.]
            p = p[visible(p, normal, unit(np.array(d)))]
        if kind == 'piece':  # 30 to 60 % from one end of the longest side
            c = p @ np.where(size == size.max(), 1, .25 * r.normal(size=3))
            c = c * r.choice([-1, 1])
            p = p[c <= np.quantile(c, r.uniform(.3, .6))]
        if kind == 'lines':  # bands across the part, thinner on one half
            d = unit(np.array([.3 * r.normal(), .3 * r.normal(), 1.]))
            if r.random() < .5:
                p = p[visible(p, normal, d)]
            u = p @ np.array([1., .15, .1]) / (long / 70)
            p = p[np.abs(u - np.round(u)) < .03]
            p = p[(p[:, 1] > middle[1]) | (r.random(len(p)) < .35)]
        p = p[r.permutation(len(p))[:n]]
    if kind == 'dent':  # 1 mm, over 2 to 3 cm2
        far = np.linalg.norm(p - p[r.integers(len(p))], axis=1) / (12 if long > 60 else 5)
        up = np.zeros(3)
        up[np.argmin(size)] = r.choice([-1, 1])
        p, allow = p + np.exp(-far**2 * 2)[:, None] * up * parts.scale(part), .2 * parts.scale(part)
    if kind == 'warp':  # 0.3 mm at the ends
        a, up = np.argmax(size), np.zeros(3)
        up[np.argmin(size)] = 1
        p, allow = p + (.3 * parts.scale(part) * ((p[:, a] - middle[a]) / (size[a] / 2))**2)[:, None] * up, .3 * parts.scale(part)
    p = p + r.normal(size=p.shape) * noise
    if kind == 'outliers':
        o = r.random(len(p)) < .01
        p[o] += r.normal(size=(o.sum(), 3)) * .03 * long
    for s in STARTS[:si + 1]:  # the draws of the starts before this one are part of the stream
        v = unit(r.normal(size=3))
        shift, rot = r.uniform(-1, 1, 3) * min(3, .03 * long), turn(r.uniform(1, 4) * v)
        if s == 'mid':
            rot, shift = turn(r.uniform(10, 40) * v), shift * 1.5
        if s in ('half', 'quarter'):
            a = np.zeros(3)
            a[r.integers(3)] = 1
            rot = turn(a * (180 if s == 'half' else 90 * r.choice([-1, 1]))) * turn(2 * v)
        if s == 'shift':
            a, shift = np.argsort(size)[::-1][r.choice([0, 0, 1])], np.zeros(3)
            shift[a] = r.choice([-1, 1]) * r.uniform(.05, .35) * size[a]
        if s == 'search':
            rot = parts.Rotation.random(random_state=int(r.integers(1 << 30)))
            shift = r.uniform(-1, 1, 3) * long
    params = {} if (seed + ki + si) % 2 else dict(P2P)
    if part in SHAFTS and (ki + si // 2 + seed) % 2:
        params['dof_locks'] = ['rx']
    return placed(part, seed, kind, start, p, rot, shift, noise, allow, params, faces)

def placed(part, seed, kind, start, p, rot, shift, noise, allow=0., params=None, faces=None):
    R, middle = rot.as_matrix(), frame(part)[2]
    t = middle + shift - R @ middle
    return Case(f'{part}.{seed}.{kind}.{start}', part, kind, start, p @ R.T + t, R, t, noise, allow, params or {}, faces)

def slight(r):
    v = unit(r.normal(size=3))
    return turn(r.uniform(.5, 2) * v), r.uniform(-1, 1, 3)

def ruled(part, spacing, both, r):
    """Thin lines `spacing` mm apart, from above or from above and below, each side with lines of its own."""
    p, normal = sampled(*source(part), 2_000_000, r)
    out = []
    for side in (1, -1) if both else (1,):
        seen = visible(p, normal, unit(np.array([.1, .15, side])))
        a = r.uniform(-.5, .5)
        w = p @ [np.cos(a), np.sin(a), 0] / spacing + r.random()
        out.append(p[seen & (np.abs(w - np.round(w)) * spacing < .04)])
    p = np.concatenate(out)
    return p[r.permutation(len(p))[:15000]]

# Directions that are held, and whether the start has their true value.
LOCKS = [(['tz', 'rx', 'ry'], [1, 1, 0], [0, 0, 3]), (['rz'], [1, 1, 1], [2, 0, 0]), (['ty'], [1, 0, 1], [0, 0, 0])]
WRONG_LOCKS = [(['tz'], [0, 0, 2], [0, 0, 1]), (['rz'], [1, 1, 0], [0, 0, 3]), (['ty'], [0, 2, 0], [0, 0, 0])]

def aimed(part, seed, kind, start):
    """A case of the list targeted: `turn-z-60`, `pitch-x-26`, `locked`, `mislocked`, or a thin or ruled scan `close`."""
    what, *more = start.split('-')
    small = parts.scale(part)
    noise, params, faces = NOISE[seed % 3] * small, {}, None
    v, f = source(part)
    if what in ('turn', 'pitch', 'diagonal'):
        axis, by = 'xyz'.index(more[0]), float(more[1])
        whole = what == 'turn' and by != 180 and kind == 'full'
        r = np.random.default_rng(seed if whole else [seed, axis, list(PARTS).index(part)])
        p, normal = sampled(v, f, 10000 if whole else 60000, r)
        if kind == 'oneside':
            p = p[visible(p, normal, unit(np.array([.3 * r.normal(), .3 * r.normal(), 1.])))]
        if not whole:
            p = p[r.permutation(len(p))[:10000]]
        p = p + r.normal(size=p.shape) * noise
        along = np.eye(3)[axis]
        rot, shift = slight(r)
        shift = shift * small
        if what == 'turn':
            rot = turn(along * by) * rot
        elif what == 'diagonal':
            shift = shift + by * r.choice([-1, 1], 3) * [1, 1, 0]
        else:
            shift = shift + along * by * r.choice([-1, 1])
        return placed(part, seed, kind, start, p, rot, shift, noise)
    r = np.random.default_rng([seed, list(PARTS).index(part), zlib.crc32(f'{kind}.{start}'.encode())])
    if kind.startswith('ruled'):
        p = ruled(part, float(kind[5:-1]), kind[-1] == 'b', r)
    elif kind == 'meshdense':
        p, faces = mesh(part, parts.SCANNED, 1.5)
    else:
        p, _ = sampled(v, f, 12000, r)
    p = p + r.normal(size=p.shape) * noise
    if start == 'close':
        rot, shift = slight(r)
        return placed(part, seed, kind, start, p, rot, shift * .5, noise, 0., params, faces)
    held, shift, deg = (LOCKS if start == 'locked' else WRONG_LOCKS)[seed // 3 % 3]
    return placed(part, seed, kind, start, p, turn(deg), np.array(shift, float) * small, noise, 0., {'dof_locks': held})

def targets():
    for part, by in parts.DIAGONALS.items():
        for kind in ('full', 'oneside', 'full'):
            yield part, kind, f'diagonal-x-{by}'
    for table, word in ((TURNS, 'turn'), (PITCHES, 'pitch')):
        for part, moves in table.items():
            for axis, by in moves:
                for kind in ('full', 'oneside'):
                    yield part, kind, f'{word}-{"xyz"[axis]}-{by}'
    for part in ('thinplate', 'bentsheet', 'flangedsheet', 'housing', 'ubracket', 'casting', 'tube', 'blade'):
        for kind in ('ruled1t', 'ruled1b', 'ruled3t', 'ruled3b', 'ruled8t', 'ruled8b'):
            yield part, kind, 'close'
    for part in ('small_l', 'thinplate', 'bentsheet', 'lbracket', 'flangedsheet', 'perforated', 'tube'):
        for kind in ('full', 'meshdense'):
            yield part, kind, 'close'
    for part in ('lbracket', 'housing', 'blk_hole', 'flange', 'casting', 'groove_off', 'blade', 'hump'):
        yield part, 'full', 'locked'
        yield part, 'full', 'mislocked'

def build(name):
    part, seed, kind, start = name.split('.')
    if part.startswith('faulty_'):
        return faulty.build(part, int(seed), kind, start)
    if kind in clutter.EVERY:
        return clutter.build(part, int(seed), kind, start)
    case = (mixed if start in STARTS and kind in KINDS else aimed)(part, int(seed), kind, start)
    if known := silent().get(name):
        pose = [*parts.Rotation.from_matrix(case.R).as_rotvec(degrees=True), *case.t]
        if np.abs(np.array(pose) - [float(known[k]) for k in list(known)[1:7]]).max() > .01:
            raise ValueError(f'{name} is not the case that was reported; are the versions those of requirements.txt?')
    return case

@lru_cache
def silent():
    """The 23 cases of the review of 5d69d1289, with start pose and error as they were reported there."""
    with open(Path(__file__).with_name('silent.csv')) as f:
        return {row['case']: row for row in csv.DictReader(f)}

def names(which, seed, runs):
    """The names of a list: each part in turn, its cases in an order that follows from the seed. A list that is used up
    goes on with the next seed."""
    if which == 'silent':
        return list(silent())[:runs]
    out = []
    while len(out) < runs:
        if which == 'targeted':
            every = list(targets())
        elif which == 'clutter':
            every = [c for c in clutter.cases()]
        elif which == 'leave':
            every = list(clutter.leaving())
        elif which == 'faulty':
            every = list(faulty.cases())
        elif which == 'locks':
            every = [(p, 'full', f'held-{d}') for p in PARTS for d in ('tx', 'ty', 'tz', 'rx', 'ry', 'rz')
                     if not (p in parts.ROUND + ('shaft_key', 'shaft_hole') and d == 'rx')]
        else:
            starts = ['search'] if which == 'search' else STARTS[:-1]
            every = [(p, k, s) for p in PARTS for k in KINDS for s in starts]
        r = np.random.default_rng([seed, zlib.crc32(which.encode())])
        by_part = {}
        for i in r.permutation(len(every)):
            by_part.setdefault(every[i][0], []).append(every[i])
        while any(by_part.values()):
            for p, k, s in [left.pop() for left in by_part.values() if left]:
                # The noise and the locks of a targeted case follow from its seed, so there each has one of ten.
                out.append(f'{p}.{seed * 10 + len(out) % 10 if which in TENS else seed}.{k}.{s}')
        seed += 1
    return out[:runs]

import clutter  # noqa: E402  they need what is above
import faulty  # noqa: E402
