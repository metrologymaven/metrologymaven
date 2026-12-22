#!/usr/bin/env python3
"""Fixtures and exact oracle of KRN.ENV.MCC.CVX (minimum circumscribed circle and sphere).

CC-BY-4.0 project data. The point generator is that of `synth.py`. Every case plants its contacts on
the circle or sphere of radius R + A about the centre and draws every other point with a radius from
R to R + A - g.

# Oracle (exact)

In rational arithmetic on the rounded coordinates: the centre `c*` equidistant from the planted
points in their span, its barycentric weights in them all positive, and every other point strictly
nearer to `c*`. A ball about any other centre that holds the planted points is then larger, so this
one is the global optimum and the planted points are its contacts. Radius and centre are rounded
from 60 digits.

Run: python fixtures/fit/make_mcc_cvx_fixtures.py [--check]
"""

from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

import synth

OUT = Path(__file__).resolve().parent / "mcc-cvx-v1" / "cases.txt"
getcontext().prec = 60

H = 0.8660254037844386
S = 0.5773502691896258
# Contact directions: 2 opposite, 3 around, 4 at the corners of a tetrahedron, and an acute but
# uneven triple.
PAIR = [[0.6, 0.8, 0.0], [-0.6, -0.8, 0.0]]
TRIPLE = [[1.0, 0.0, 0.0], [-0.5, H, 0.0], [-0.5, -H, 0.0]]
UNEVEN = [[1.0, 0.0, 0.0], [-0.96, 0.28, 0.0], [-0.6, -0.8, 0.0]]
TILTED = [[0.0, 0.6, 0.8], [0.0, 0.28, -0.96], [0.0, -0.8, 0.6]]
TETRA = [[S, S, S], [S, -S, -S], [-S, S, -S], [-S, -S, S]]
ALL = ([0.0, 0.0, 1.0], -2.0)

# id, dim, n, seed, R, A, g, centre, contact directions, (middle direction, cut)
CASES = [
    ("c-pair", 2, 4, 1, 0.005, 1e-4, 2e-5, [0.0, 0.0, 0.0], PAIR, ALL),
    ("c-triple", 2, 50, 2, 0.01, 1e-4, 1e-7, [0.012, -0.034, 0.5], TRIPLE, ALL),
    ("c-uneven", 2, 1000, 3, 0.025, 5e-5, 1e-7, [-0.25, 0.125, 0.0], UNEVEN, ALL),
    ("c-arc", 2, 500, 4, 0.02, 2e-5, 1e-7, [0.1, 0.2, 0.0], PAIR, ([0.8, -0.6, 0.0], 0.05)),
    ("c-far", 2, 360, 5, 0.0125, 1e-4, 1e-6, [1500.0, -2250.0, 0.0], TRIPLE, ALL),
    ("c-many", 2, 100000, 6, 0.03, 3e-4, 1e-6, [0.4, 0.3, 0.0], UNEVEN, ALL),
    ("s-four", 3, 60, 7, 0.006, 1e-4, 1e-7, [0.01, 0.02, 0.03], TETRA, ALL),
    ("s-three", 3, 800, 8, 0.0127, 5e-5, 1e-7, [-0.3, 0.2, 0.1], TILTED, ALL),
    ("s-pair", 3, 300, 9, 0.02, 1e-5, 1e-7, [0.0, 0.0, 0.0], PAIR, ALL),
    ("s-cap", 3, 400, 10, 0.015, 1e-5, 1e-7, [0.05, 0.0, -0.05], TRIPLE, ([0.0, 0.0, 1.0], 0.0)),
    ("s-far", 3, 2000, 11, 0.025, 2e-4, 1e-6, [800.0, 600.0, -1000.0], TETRA, ALL),
    ("s-many", 3, 100000, 12, 0.05, 4e-4, 1e-6, [0.5, -0.5, 1.25], TETRA, ALL),
]


def oracle(pts, ids, dim):
    v = [[Fraction(x) for x in pts[i][:dim]] for i in ids]
    u = [[a - b for a, b in zip(p, v[0])] for p in v[1:]]
    gram = [[sum(x * y for x, y in zip(a, b)) for b in u] for a in u]
    beta = synth.solve(gram, [gram[k][k] / 2 for k in range(len(u))])
    assert all(b > 0 for b in beta) and sum(beta) < 1, "the centre is not inside the contacts"
    c = [v[0][j] + sum(b * a[j] for b, a in zip(beta, u)) for j in range(dim)]
    r2 = sum((x - y) ** 2 for x, y in zip(v[0], c))
    cd = [Decimal(x.numerator) / Decimal(x.denominator) for x in c]
    r2d = Decimal(r2.numerator) / Decimal(r2.denominator)
    planted = set(ids)
    for i, p in enumerate(pts):
        if i not in planted:
            assert sum((Decimal(x) - y) ** 2 for x, y in zip(p, cd)) < r2d, f"point {i} is outside"
    return float(r2d.sqrt()), [float(x) for x in cd]


def text():
    out = [
        "# KRN.ENV.MCC.CVX. Written by fixtures/fit/make_mcc_cvx_fixtures.py (CC-BY-4.0). Do not edit.",
        "# Lines of points: see fixtures/fit/synth.py. Numbers are binary64 bits, metres.",
    ]
    for cid, dim, n, seed, r, a, g, c, dirs, (m, cut) in CASES:
        ra = r + a
        plants = {synth.spread(k, n, len(dirs)): [c[j] + ra * d[j] for j in range(3)] for k, d in enumerate(dirs)}
        pts, lines = synth.ball(n, seed, dim, c, r, a - g, m, cut, plants)
        ids = sorted(plants)
        radius, centre = oracle(pts, ids, dim)
        out += [f"case {cid}", *lines, f"kind {'circle' if dim == 2 else 'sphere'}"]
        out += [f"radius {synth.hx(radius)}", f"centre {synth.hexes(centre)}"]
        out += ["contacts " + " ".join(map(str, ids)), "end"]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    synth.main(OUT, text)
