#!/usr/bin/env python3
"""Fixtures and oracle of KRN.MZ.RND.SPH (minimum-zone sphere). CC-BY-4.0 project data.

The point generator is that of `synth.py`. Every case plants five critical points, some on the sphere
of radius R + W about the centre and some on that of radius R, and draws the others between them, at
least W / 100 away from both.

# Oracle

The zone's centre `c*` is as far from every outer critical point as from the others of its side, and
the same for the inner ones: three linear equations, solved in rational arithmetic on the rounded
points. The width is the difference of the two distances, rounded from 60 digits. Checked:

- every other point lies strictly between the two spheres about `c*`;
- the optimality condition: positive weights, summing to 1 on each side, for which the weighted
  directions of the outer points equal those of the inner ones. It makes `c*` a strict local
  minimum, since the width is at least its weighted combination of distances;
- no better centre at 4 000 places from a hundredth of the width to 1 000 radii away (seeded,
  on the critical points and 2 000 of the others). This is a search and not a proof.

The cap case has every point within 20 degrees of +z: the fit must refuse it.

Run: python fixtures/fit/make_mz_sph_fixtures.py [--check]
"""

import math
import random
from decimal import Decimal, getcontext
from fractions import Fraction
from pathlib import Path

import synth

OUT = Path(__file__).resolve().parent / "mz-sph-v1" / "cases.txt"
getcontext().prec = 60

H = 0.8660254037844386
POLES = [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]]
RING = [[1.0, 0.0, 0.0], [-0.5, H, 0.0], [-0.5, -H, 0.0]]
# Within a hemisphere: a pair at 60 degrees from +z, and the pole with a pair near the equator, whose
# weighted mean (weights 3/8, 5/16, 5/16) is that of the first pair.
LOW2 = [[H, 0.0, 0.5], [-H, 0.0, 0.5]]
LOW3 = [[0.0, 0.0, 1.0], [0.0, 0.9797958971132712, 0.2], [0.0, -0.9797958971132712, 0.2]]
ALL = ([0.0, 0.0, 1.0], -2.0)
HALF = ([0.0, 0.0, 1.0], 0.0)

# id, n, seed, R, W, centre, outer directions, inner directions, (middle, cut)
CASES = [
    ("full-poles", 60, 1, 0.0125, 2e-5, [0.01, -0.02, 0.03], POLES, RING, ALL),
    ("full-ring", 500, 2, 0.02, 5e-6, [0.0, 0.0, 0.0], RING, POLES, ALL),
    ("full-ref-ball", 5000, 3, 0.015, 5e-7, [0.4, -0.3, 0.2], POLES, RING, ALL),
    ("half-2-3", 200, 4, 0.0125, 1e-5, [0.05, 0.02, -0.1], LOW2, LOW3, HALF),
    ("half-3-2", 1500, 5, 0.03, 2e-6, [-0.2, 0.5, 0.1], LOW3, LOW2, HALF),
    ("full-far", 400, 6, 0.025, 5e-5, [900.0, -400.0, 150.0], RING, POLES, ALL),
    ("full-many", 100000, 7, 0.05, 1e-5, [0.1, 0.2, 0.3], POLES, RING, ALL),
    ("half-many", 100000, 8, 0.05, 2e-5, [0.1, 0.2, 0.3], LOW2, LOW3, HALF),
]


def dec(x):
    return Decimal(x.numerator) / Decimal(x.denominator)


def oracle(pts, outer, inner):
    fr = [[Fraction(x) for x in pts[i]] for i in outer + inner]
    m, b = [], []
    for side in (fr[: len(outer)], fr[len(outer) :]):
        for p in side[1:]:
            m.append([2 * (x - y) for x, y in zip(p, side[0])])
            b.append(sum(x * x - y * y for x, y in zip(p, side[0])))
    c = [dec(x) for x in synth.solve(m, b)]

    def dist(p):
        return sum((Decimal(x) - y) ** 2 for x, y in zip(p, c)).sqrt()

    ro, ri = dist(pts[outer[0]]), dist(pts[inner[0]])
    planted = set(outer + inner)
    for i, p in enumerate(pts):
        assert i in planted or ri < dist(p) < ro, f"point {i} is outside the zone"
    # Weights: sum l_k u_k - sum m_j v_j = 0, sum l = sum m = 1.
    k = len(outer)
    col = []
    for a, i in enumerate(outer + inner):
        r = ro if a < k else ri
        s = 1 if a < k else -1
        col.append([s * (Decimal(x) - y) / r for x, y in zip(pts[i], c)] + [Decimal(a < k), Decimal(a >= k)])
    w = synth.solve([[col[a][e] for a in range(5)] for e in range(5)], [Decimal(0)] * 3 + [Decimal(1)] * 2)
    assert min(w) > Decimal("0.05"), f"weights {w}"

    rng = random.Random(1)
    some = [pts[i] for i in planted] + rng.sample(pts, min(len(pts), 2000))
    cf, width = [float(x) for x in c], float(ro - ri)
    for t in range(4000):
        far = width * 0.01 * (1e5 * float(ro) / width) ** (t / 3999)
        d = [rng.gauss(0, 1) for _ in range(3)]
        s = far / math.hypot(*d)
        x = [a + s * b for a, b in zip(cf, d)]
        near = some if t % 100 == 0 else some[:5]
        r = [math.dist(p, x) for p in near]
        if max(r) - min(r) <= width * (1 + 1e-9):
            r = [math.dist(p, x) for p in some]
            assert max(r) - min(r) > width, "a better centre"
    return float(ro), float(ri), float(ro - ri), [float(x) for x in c]


def text():
    out = [
        "# KRN.MZ.RND.SPH. Written by fixtures/fit/make_mz_sph_fixtures.py (CC-BY-4.0). Do not edit.",
        "# Lines of points: see fixtures/fit/synth.py. Numbers are binary64 bits, metres.",
    ]
    for cid, n, seed, r, w, c, outer, inner, (m, cut) in CASES:
        dirs = [(r + w, d) for d in outer] + [(r, d) for d in inner]
        at = [synth.spread(k, n, 5) for k in range(5)]
        plants = {i: [c[j] + rho * d[j] for j in range(3)] for i, (rho, d) in zip(at, dirs)}
        pts, lines = synth.ball(n, seed, 3, c, r + 0.01 * w, 0.98 * w, m, cut, plants)
        o, i = at[: len(outer)], at[len(outer) :]
        ro, ri, width, centre = oracle(pts, o, i)
        out += [f"case {cid}", *lines]
        out += [f"outer {synth.hx(ro)}", f"inner {synth.hx(ri)}", f"width {synth.hx(width)}"]
        out += [f"centre {synth.hexes(centre)}", "critical_outer " + " ".join(map(str, o))]
        out += ["critical_inner " + " ".join(map(str, i)), "end"]
    c20 = math.cos(math.pi / 9)
    _, lines = synth.ball(400, 9, 3, [0.0, 0.0, 0.0], 0.02, 1e-6, [0.0, 0.0, 1.0], round(c20, 12), {})
    out += ["case cap-20", *lines, "refused insufficient_coverage", "end"]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    synth.main(OUT, text)
