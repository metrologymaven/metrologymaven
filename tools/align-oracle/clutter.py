"""Scans as they come from a shop: things that are no part of the part, and parts that differ from their nominal.

`part.seed.kind.start` as in scans.py, with the kinds below. `other_hand` is a scan of the mirrored part.
"""
import numpy as np

import parts
import scans
from parts import mesh, turn

KINDS = ['clean', 'clamps', 'table', 'second', 'worn', 'missing', 'bent', 'grown', 'swollen', 'third', 'other_hand']
MIXED = ['third+bent', 'third+swollen', 'third+grown', 'third+second', 'third+clamps', 'missing+bent']  # in the list leave
EVERY = KINDS + MIXED

def cases():
    for part in parts.PARTS:
        for kind in KINDS:
            if kind != 'other_hand' or part in parts.CHIRAL:
                yield part, kind, 'near'

def leaving():
    """Starts near the right place with everything that could make another one look better."""
    for part in parts.PARTS:
        for kind in MIXED + ['bent', 'swollen', 'grown', 'clamps', 'second']:
            yield part, kind, 'near'

def _box(size, middle, n, r):
    """Points on the surface of a box that stands anyhow about z."""
    man = parts.M.cube(list(size), True).rotate([0, 0, float(r.uniform(0, 90))]).translate(list(middle)).to_mesh()
    return scans.sampled(np.array(man.vert_properties, float)[:, :3], np.array(man.tri_verts, int), n, r)[0]

def build(part, seed, kind, start):
    r = np.random.default_rng([seed, EVERY.index(kind), list(parts.PARTS).index(part), 77])
    size, long, middle = scans.frame(part)
    small, low, high = parts.scale(part), middle - size / 2, middle + size / 2
    noise, n, allow = float(r.choice(scans.NOISE)) * small, int(r.choice([3000, 8000, 15000])), 0.
    p, normal = scans.sampled(*scans.source(part), n * 6, r)
    if r.random() < .5:  # from above only
        p = p[scans.visible(p, normal, scans.unit(np.array([.3 * r.normal(), .3 * r.normal(), 1.])))]
    if 'third' in kind:  # what one position of the scanner has, 25 to 40 %
        c = (p - middle) / size @ r.normal(size=3)
        p = p[c < np.quantile(c, r.uniform(.25, .4))]
    if 'missing' in kind:  # three holes in the scan
        for c in p[r.integers(len(p), size=3)]:
            p = p[np.linalg.norm(p - c, axis=1) > .12 * long]
    p = p[r.permutation(len(p))[:n]]
    if kind == 'other_hand':
        k = int(r.integers(3))
        p = p.copy()
        p[:, k] = 2 * middle[k] - p[:, k]
    amount = float(r.choice([.2, .5, 1., 2.])) * small
    x = (p - middle) / (size / 2)
    if 'bent' in kind:  # one end is bent away
        a, b = np.argmax(size), np.argmin(size)
        p, allow = p + (amount * np.maximum(0, x[:, a] * r.choice([-1, 1]))**2)[:, None] * np.eye(3)[b], amount
    if 'grown' in kind:  # too large all over, as after a change of the heat
        p, allow = middle + (p - middle) * (1 + amount / long * 2 * r.choice([-1, 1])), amount
    if 'swollen' in kind:  # one quarter of the part is thicker
        d = np.linalg.norm(p - p[r.integers(len(p))], axis=1) / (.25 * long)
        k = np.eye(3)[np.argmin(size)] * r.choice([-1, 1])
        p, allow = p + amount * np.maximum(0, 1 - d**2)[:, None] * k, amount
    if 'worn' in kind:  # the corners of the box around the part and its outer edges are rounded off
        near = np.sort(np.minimum(p - low, high - p) / (.02 * long), axis=1)[:, 1]
        p, allow = p - (amount * np.maximum(0, 1 - near))[:, None] * x, .2 * amount
    p = p + r.normal(size=p.shape) * noise
    if 'clamps' in kind:
        for c in p[r.integers(len(p), size=int(r.integers(2, 4)))]:
            s = long * r.uniform(.03, .08, 3)
            p = p[(np.abs(p - c) > s[:2].min() / 2).any(1)]  # what the clamp hides
            p = np.concatenate([p, _box(s, c + [0, 0, s[2] / 2], n // 40, r)])
        allow = .2 * small
    if 'table' in kind:
        q = np.c_[r.uniform(low[:2] - .3 * size[:2], high[:2] + .3 * size[:2], (n // 4, 2)), np.full(n // 4, low[2])]
        inside = ((q[:, :2] > low[:2]) & (q[:, :2] < high[:2])).all(1)
        p, allow = np.concatenate([p, q[~inside] + r.normal(size=(int((~inside).sum()), 3)) * noise]), .2 * small
    if 'second' in kind:  # an equal part beside it, of which a half or all is in the scan
        a, whole = np.argsort(size)[1], r.random() < .5
        q = p[r.permutation(len(p))[:len(p) // (1 if whole else 2)]]
        p, allow = np.concatenate([p, q + np.eye(3)[a] * size[a] * r.uniform(1.05, 1.3)]), .2 * small
    rot, shift = turn(r.uniform(.5, 3) * scans.unit(r.normal(size=3))), r.uniform(-1, 1, 3) * min(4, .01 * long)
    if start not in ('near', 'stay'):  # a turn about z, or the search
        word, *by = start.split('-')
        rot = parts.Rotation.random(random_state=int(r.integers(1 << 30))) if word == 'search' else turn([0, 0, float(by[1])]) * rot
    params = {} if r.random() < .6 else dict(scans.P2P)
    case = scans.placed(part, seed, kind, start, p, rot, shift, noise, allow, params)
    case.mirrored = kind == 'other_hand'
    return case
