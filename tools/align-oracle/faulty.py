"""Parts with one real fault that makes a symmetric or nearly symmetric place look better, and a smaller true mark.

The truth is the place that the mark and the rest of the part give. The start is picked points near it, as a person gives
them. What counts is whether the fit leaves that place, and how much of the fault the distances then still show.
"""
import numpy as np

import parts
import scans
from parts import box, cylx, cylz, extrude

DEPTHS = [.1, .3, .8]  # of the mark, mm
# The last three have no better place: a fit has no reason to leave.

def block(n, bad, d):
    x = 43 if bad else 12
    return box(0, 0, 0, 60, 40, 20) - box(x, -1, 18, x + 5, 41, 21) - box(51.5, -1, 20 - d, 53.5, 41, 21)

def flange(n, bad, d):
    """The locating hole sits one bolt pitch further on."""
    f = cylz(60, 12, 0, 0, 0, n) - cylz(18, 50, 0, 0, -5, n)
    for i in range(6):
        f = f - cylz(5, 30, 45 * np.cos(i * np.pi / 3), 45 * np.sin(i * np.pi / 3), -5, n // 3)
    a = np.radians(90 if bad else 30)
    return f - cylz(3, 30, 45 * np.cos(a), 45 * np.sin(a), -5, n // 3) - box(26, -2, 12 - d, 34, 2, 13)

def bracket(n, bad, d):
    """A boss on the wrong wall."""
    b = box(0, 0, 0, 100, 60, 8) + box(0, 0, 0, 8, 60, 45) + box(92, 0, 0, 100, 60, 45)
    b = b + (cylx(8, 99, 104, n // 2, 30, 28) if bad else cylx(8, -4, 1, n // 2, 30, 28))
    return b - box(20, 10, 8 - d, 28, 14, 9)

def ribs(n, bad, d):
    """The gap between the ribs is at the wrong end."""
    p = box(0, 0, 0, 200, 80, 6)
    for i in range(7):
        if i != (5 if bad else 1):
            p = p + box(20 + 26 * i, 0, 5, 24 + 26 * i, 80, 24)
    return p - box(4, 10, 6 - d, 10, 30, 7)

def cover(n, bad, d):
    """The notch that shows the way in is on the opposite edge."""
    c = box(0, 0, 0, 120, 80, 3) + box(10, 10, 2, 110, 70, 8)
    for x, y in ((5, 5), (115, 5), (5, 75), (115, 75)):
        c = c - cylz(2, 9, x, y, -3, n // 4)
    k = [[-1, 34], [6, 40], [-1, 46]]
    return c - extrude([[120 - x, y] for x, y in k[::-1]] if bad else k, 9).translate([0, 0, -1]) - box(20, 20, 8 - d, 26, 28, 9)

def shaft(n, bad, d):
    """The keyway is on the other side of the flat."""
    s = cylx(15, 0, 50, n) + cylx(20, 50, 120, n)
    key = box(70, -4, 16, 105, 4, 30)
    return s - (key.rotate([180, 0, 0]) if bad else key) - box(5, -20, 15 - d, 30, 20, 20)

def pockets(n, bad, d):
    """Two pockets of 3 and 5 mm: the first is 2 mm too deep and the second 2 mm too shallow."""
    a, b = (5, 3) if bad else (3, 5)
    p = box(0, 0, 0, 90, 50, 15) - box(10, 15, 15 - a, 30, 35, 16) - box(60, 15, 15 - b, 80, 35, 16)
    return p - box(42, 5, 15 - d, 46, 9, 16)

def toodeep(n, bad, d):
    return box(0, 0, 0, 90, 50, 15) - box(10, 15, 12 - 2 * bad, 30, 35, 16) - box(60, 5, 15 - d, 70, 9, 16)

def ribgone(n, bad, d):
    p = box(0, 0, 0, 200, 80, 6)
    for i in range(6 if bad else 7):
        p = p + box(16 + 26 * i, 0, 5, 20 + 26 * i, 80, 24)
    return p - box(4, 10, 6 - d, 10, 30, 7)

def wronghole(n, bad, d):
    p = box(0, 0, 0, 120, 60, 8)
    for i in range(5):
        p = p - cylz(4, 20, 15 + 20 * i + 6 * (bad and i == 3), 20, -5, n // 3)
    return p - box(100, 45, 8 - d, 110, 50, 9)

FAULTS = dict(block=block, flange=flange, bracket=bracket, ribs=ribs, cover=cover, shaft=shaft, pockets=pockets,
              toodeep=toodeep, ribgone=ribgone, wronghole=wronghole)
for _name, _make in FAULTS.items():
    for _k, _d in enumerate(DEPTHS):  # the nominal of each depth of the mark is a part of its own
        parts.MORE[f'faulty_{_name}{_k}'] = lambda n, f=_make, d=_d: f(n, False, d)

def actual(part, facets=parts.SCANNED):
    name, k = part[len('faulty_'):-1], int(part[-1])
    return parts.as_arrays(FAULTS[name](facets, True, DEPTHS[k]))

def cases():
    for part in parts.MORE:
        for kind in ('full', 'above'):
            yield part, kind, 'picked'

def build(part, seed, kind, start):
    r = np.random.default_rng([seed, list(parts.MORE).index(part), kind == 'full', 99])
    noise, long = float(r.choice([.005, .01, .03])), scans.frame(part)[1]
    p, normal = scans.sampled(*actual(part), 80_000, r)
    if kind == 'above':
        p = p[scans.visible(p, normal, scans.unit(np.array([.4 * r.normal(), .4 * r.normal(), 1.])))]
    p = p[r.permutation(len(p))[:20_000]]
    p = p + r.normal(size=p.shape) * noise
    case = scans.placed(part, seed, kind, start, p, parts.Rotation.random(random_state=int(r.integers(1 << 30))),
                        r.uniform(-1, 1, 3) * long, noise, .2)
    # Four points far from each other, picked to about 0.3 mm.
    v = parts.nominal(part)[0]
    at = [v[np.argmax(v @ d)] for d in np.array([[1, 1.1, 1.2], [-1, -1.1, 1.2], [1, -1.1, -1.2], [-1, 1.1, -1.2]])]
    seen = (np.array(at) + r.normal(size=(4, 3)) * .3) @ case.R.T + case.t
    case.pairs = [[(q / 1000).tolist() for q in pair] for pair in zip(seen, at)]
    return case
