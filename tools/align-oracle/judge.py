"""Whether an alignment is right, from the true place alone, and whether a doubt about it is true.

RIGHT   the largest displacement of a corner of the nominal part is at most
        0.1 mm            what the fit may leave by itself and by the facets of the nominal
        + sigma           of the noise, three times that below 1,000 points: few points average less out
        + 0.3 or 0.2 mm   for the warp or the dent, by which a right fit is pulled off itself
WRONG   it is above 1 mm. That is far outside every allowance: at most 0.55 mm.
between not counted as either.

The displacement counts over the whole part, also where a partial scan has no points. A motion that maps the part exactly
onto itself is no error: the listed ones, and every turn of the plain shaft.
"""
from functools import lru_cache

import numpy as np
from scipy.spatial import cKDTree

import scans
from parts import NOMINAL, ROUND, SYMMETRIES, TURNS, Rotation, mesh, nominal, scale, turn

BASE, WRONG, FEW = .1, 1., 1000
MILD = {'fit_not_checked', 'weakly_held', 'few_points_hold'}
DOUBTS = {'poor_fit', 'fits_another_way', 'covers_part', 'better_place', 'moved_to_better_place', 'far_points', 'not_judged',
          'faces_not_scanned'} | MILD

def limit(case):
    return BASE * scale(case.part) + case.noise * (3 if len(case.points) < FEW else 1) + case.allow

def error(case, r, t):
    """The largest displacement in mm of the part, put where the scan was and brought back by the pose found."""
    v = nominal(case.part)[0]
    turned, off = r @ case.R, r @ case.t + t
    same = [(np.eye(3), np.zeros(3)), *SYMMETRIES.get(case.part, [])]
    if case.part in ROUND:
        a = np.arctan2(turned[2, 1] - turned[1, 2], turned[1, 1] + turned[2, 2])
        same.append((Rotation.from_rotvec([a, 0, 0]).as_matrix(), np.zeros(3)))
    return min(np.linalg.norm(v @ (turned - s).T + off - m, axis=1).max() for s, m in same)

def verdict(case, err):
    """A mirrored part has no right place. Where the part itself differs by much, wrong begins at twice the allowance."""
    if case.mirrored:
        return 'WRONG'
    return 'RIGHT' if err <= limit(case) else 'WRONG' if err > max(WRONG * scale(case.part), 2 * limit(case)) else 'between'

@lru_cache(4)
def _surface(part):
    q, n = scans.sampled(*mesh(part, NOMINAL), 400_000, np.random.default_rng(0))
    return cKDTree(q), q, n

def _feet(part, p):
    tree, q, n = _surface(part)
    d, i = tree.query(p, 6)
    plane = ((p[:, None] - q[i]) * n[i]).sum(2)
    # At an edge the nearest samples can be on either face, so the smallest distance to their planes counts.
    return np.where(d[:, 0] < 1.5, np.abs(plane).min(1), d[:, 0]), plane[:, 0], n[i[:, 0]]

def _settled(part, p, steps=40):
    """A plain point-to-plane fit of our own, from where the points are."""
    for _ in range(steps):
        _, e, n = _feet(part, p)
        c = p.mean(0)
        x = np.linalg.lstsq(np.c_[np.cross(p - c, n) / 30, n], -e, rcond=1e-6)[0]
        p = (p - c) @ Rotation.from_rotvec(x[:3] / 30).as_matrix().T + c + x[3:]
        if np.abs(x).max() < 1e-6:
            break
    return p

def _worse(case, there, here):
    """Whether the scan itself shows that it lies worse `there`: more than 3 points further off by 0.1 mm and 6 sigma."""
    return (there > here + BASE * scale(case.part) + 6 * case.noise).sum() > 3

def _some(case, p):
    return p[np.random.default_rng(1).permutation(len(p))[:4000]]

def shown_by_scan(case, r, t):
    """Whether the points tell the place found from the true one. If not, no program can know, but it can say so."""
    there = _feet(case.part, _some(case, case.points @ r.T + t))[0]
    here = 0 * there if case.mirrored else _feet(case.part, _some(case, case.places))[0]
    return bool(_worse(case, there, here))

def other_place(case):
    """Whether our own fit finds another place that the scan does not tell from the true one."""
    if case.part in SYMMETRIES or case.part in ROUND:
        return True
    p, middle = _some(case, case.places), scans.frame(case.part)[2]
    here = _feet(case.part, p)[0]
    turns = {(a, by) for a in range(3) for by in (90, 180, 270)}
    turns |= {(a, by * k % 360) for a, by in TURNS.get(case.part, []) for k in range(1, 7)} - {(a, 0) for a in range(3)}
    for a, by in sorted(turns):
        q = _settled(case.part, (p - middle) @ turn(np.eye(3)[a] * by).as_matrix().T + middle)
        if np.linalg.norm(q - p, axis=1).max() > WRONG and not _worse(case, _feet(case.part, q)[0], here):
            return True
    return False

def fault(case, r, t):
    """How far the faulty surface itself, without noise, is from the nominal in the true place and in the place found: the
    20th largest of 40,000 points, so that no single edge decides."""
    p, _ = scans.sampled(*scans.faulty.actual(case.part), 40_000, np.random.default_rng(2))
    found = (p @ case.R.T + case.t) @ r.T + t
    return tuple(float(np.sort(_feet(case.part, q)[0])[-20]) for q in (p, found))
