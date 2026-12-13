#!/usr/bin/env python3
"""Reference data for spec node ALN.XFM.PAIRS (project-generated, CC-BY-4.0, seed 10).

Writes two files next to this script; nothing here runs the Rust code.

`pairs_known.json`: 20 sets of 3, 4, 10 and 1,000 exact pairs within 10 m of the origin under known
transforms (179-degree rotations included), and one noisy 10-pair set with rx and ry locked.

`pairs_hard.tsv`: cases the first version of the solver got wrong. Each case is
  case <name> <locked bits, tx first> <points> <tolerance on the moved points, m>
  <measured x y z> <reference x y z> <weight>      one line per point
  pose <r, row by row> <t>
- `free-*`: noisy sets without locks: thin, heavily weighted, 1 km away, mirrored, half a turn.
  Expected pose: largest-eigenvalue quaternion of Horn's 4 x 4 matrix by shifted inverse
  iteration at 100 digits.
- `planar-*`: rx and ry locked, noisy, any angle about z, half a turn included. Expected pose: the
  closed form c = atan2(sum w (p x q)_z, sum w (p . q)_xy) at 100 digits.
- `mask-*`: every lock combination with a planted pose and exact pairs (rounded to double), so the
  best fit is the planted pose.

Run (stdlib only, Python 3.9+):
  python fixtures/aln/xfm/make_pairs_fixtures.py           # rewrite both files
  python fixtures/aln/xfm/make_pairs_fixtures.py --check   # fail if stale
"""

import json
import random
import sys
from decimal import Decimal as D, getcontext
from pathlib import Path

getcontext().prec = 100
HERE = Path(__file__).resolve().parent
PI = D("3.14159265358979323846264338327950288419716939937510582097494459")


def sincos(x):
    """Sine and cosine of a Decimal by Taylor series after halving the argument."""
    x = x / 16
    s = term = x
    c = cterm = D(1)
    for k in range(1, 30):
        cterm = -cterm * x * x / ((2 * k - 1) * (2 * k))
        term = -term * x * x / ((2 * k) * (2 * k + 1))
        c += cterm
        s += term
    for _ in range(4):
        s, c = 2 * s * c, c * c - s * s
    return s, c


def mul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def apply(r, t, p):
    return [sum(r[i][k] * p[k] for k in range(3)) + t[i] for i in range(3)]


def zyx(a, b, c):
    (sa, ca), (sb, cb), (sc, cc) = sincos(a), sincos(b), sincos(c)
    o, i = D(0), D(1)
    rz = [[cc, -sc, o], [sc, cc, o], [o, o, i]]
    ry = [[cb, o, sb], [o, i, o], [-sb, o, cb]]
    rx = [[i, o, o], [o, ca, -sa], [o, sa, ca]]
    return mul(rz, mul(ry, rx))


def axis_angle(axis, angle):
    n = sum(x * x for x in axis).sqrt()
    x, y, z = (v / n for v in axis)
    s, c = sincos(angle)
    k = 1 - c
    return [
        [c + x * x * k, x * y * k - z * s, x * z * k + y * s],
        [y * x * k + z * s, c + y * y * k, y * z * k - x * s],
        [z * x * k - y * s, z * y * k + x * s, c + z * z * k],
    ]


def dec(v):
    return [D(x) for x in v]


def flt(v):
    return [float(x) for x in v]


def centre(points, weights):
    total = sum(weights)
    return [sum(w * p[k] for p, w in zip(points, weights)) / total for k in range(3)]


def horn(measured, reference, weights):
    """Best rotation (proper) and translation for the doubles given, at 100 digits."""
    p, q, w = [dec(x) for x in measured], [dec(x) for x in reference], dec(weights)
    pm, qm = centre(p, w), centre(q, w)
    s = [[sum(wi * (a[i] - pm[i]) * (b[j] - qm[j]) for a, b, wi in zip(p, q, w)) for j in range(3)] for i in range(3)]
    n = [
        [s[0][0] + s[1][1] + s[2][2], s[1][2] - s[2][1], s[2][0] - s[0][2], s[0][1] - s[1][0]],
        [s[1][2] - s[2][1], s[0][0] - s[1][1] - s[2][2], s[0][1] + s[1][0], s[2][0] + s[0][2]],
        [s[2][0] - s[0][2], s[0][1] + s[1][0], -s[0][0] + s[1][1] - s[2][2], s[1][2] + s[2][1]],
        [s[0][1] - s[1][0], s[2][0] + s[0][2], s[1][2] + s[2][1], -s[0][0] - s[1][1] + s[2][2]],
    ]
    # An upper bound of the largest eigenvalue: shifted inverse iteration then converges to it.
    up = sum((x * x for row in n for x in row), D(0)).sqrt()
    v = [D(1), D("0.7"), D("-0.4"), D("0.3")]
    shift = up * D("1.000001")
    for _ in range(60):
        m = [[(shift if i == j else D(0)) - n[i][j] for j in range(4)] + [v[i]] for i in range(4)]
        for c in range(4):
            piv = max(range(c, 4), key=lambda r: abs(m[r][c]))
            m[c], m[piv] = m[piv], m[c]
            for r in range(4):
                if r != c:
                    f = m[r][c] / m[c][c]
                    m[r] = [x - f * y for x, y in zip(m[r], m[c])]
        v = [m[i][4] / m[i][i] for i in range(4)]
        size = sum(x * x for x in v).sqrt()
        v = [x / size for x in v]
        nv = [sum(n[i][k] * v[k] for k in range(4)) for i in range(4)]
        value = sum(a * b for a, b in zip(nv, v))
        gap = sum((a - value * b) ** 2 for a, b in zip(nv, v)).sqrt()
        if gap < up * D("1e-40"):
            break
        # From above: never below the largest eigenvalue, so never drawn to another one.
        shift = value + max(gap * 2, up * D("1e-30"))
    assert gap < up * D("1e-40"), gap / up
    a, x, y, z = v
    r = [
        [a * a + x * x - y * y - z * z, 2 * (x * y - a * z), 2 * (x * z + a * y)],
        [2 * (x * y + a * z), a * a - x * x + y * y - z * z, 2 * (y * z - a * x)],
        [2 * (x * z - a * y), 2 * (y * z + a * x), a * a - x * x - y * y + z * z],
    ]
    rp = apply(r, [D(0)] * 3, pm)
    return r, [qm[k] - rp[k] for k in range(3)]


def planar(measured, reference, weights):
    """Best rotation about z and translation (rx and ry locked), at 100 digits."""
    p, q, w = [dec(x) for x in measured], [dec(x) for x in reference], dec(weights)
    pm, qm = centre(p, w), centre(q, w)
    c = s = D(0)
    for a, b, wi in zip(p, q, w):
        a, b = [a[k] - pm[k] for k in range(3)], [b[k] - qm[k] for k in range(3)]
        c += wi * (a[0] * b[0] + a[1] * b[1])
        s += wi * (a[0] * b[1] - a[1] * b[0])
    n = (c * c + s * s).sqrt()
    c, s = c / n, s / n
    r = [[c, -s, D(0)], [s, c, D(0)], [D(0), D(0), D(1)]]
    rp = apply(r, [D(0)] * 3, pm)
    return r, [qm[k] - rp[k] for k in range(3)]


def cloud(rng, n, size, at=(0.0, 0.0, 0.0)):
    return [[at[k] + size[k] * rng.uniform(-1.0, 1.0) for k in range(3)] for _ in range(n)]


def moved(rng, points, r, t, noise):
    return [[float(x + D(noise * rng.uniform(-1.0, 1.0))) for x in apply(r, t, dec(p))] for p in points]


def known():
    rng = random.Random(10)
    cases = []
    for i in range(20):
        n = (3, 4, 10, 1000)[i % 4]
        angle = 179.0 if i < 4 else round(rng.uniform(-179.0, 179.0), 6)
        axis = [D(rng.uniform(0.2, 1.0) * rng.choice((-1.0, 1.0))) for _ in range(3)]
        r = axis_angle(axis, D(angle) * PI / 180)
        t = [D(rng.uniform(-3.0, 3.0)) for _ in range(3)]
        m = cloud(rng, n, (4.0, 4.0, 4.0))
        cases.append({
            "name": f"case_{i:02}_n{n}", "angle_deg": angle, "r": [flt(x) for x in r], "t": flt(t),
            "measured": m, "reference": moved(rng, m, r, t, 0.0),
        })
    m = cloud(rng, 10, (1.0, 1.0, 1.0))
    ref = moved(rng, m, zyx(D(0), D(0), D("2.5")), [D("0.15"), D("-0.25"), D("0.08")], 1e-3)
    r, t = planar(m, ref, [1.0] * 10)
    doc = {
        "schema": "fid-aln-xfm-pairs-fixture/1", "license": "CC-BY-4.0", "seed": 10, "cases": cases,
        "locked_rx_ry": {"measured": m, "reference": ref, "expected_r": [flt(x) for x in r],
                         "expected_t": flt(t)},
    }
    return json.dumps(doc, separators=(",", ":")) + "\n"


def hard():
    rng = random.Random(1010)
    out = ["# Licence: CC-BY-4.0. Written by make_pairs_fixtures.py; the format is described there."]

    def emit(name, mask, m, ref, w, r, t, tol):
        out.append(f"case {name} {mask} {len(m)} {tol:.1e}")
        for a, b, wi in zip(m, ref, w):
            out.append(" ".join(f"{x:.17g}" for x in [*a, *b, wi]))
        out.append("pose " + " ".join(f"{float(x):.17g}" for x in [*r[0], *r[1], *r[2], *t]))

    def free(name, m, w, angle, noise, tol, at=(0.0, 0.0, 0.0), mirror=False):
        r = axis_angle([D("0.3"), D("-0.5"), D("0.8")], D(angle) * PI / 180)
        t = [D(x) for x in at]
        src = [[p[0], p[1], -p[2]] for p in m] if mirror else m
        ref = moved(rng, src, r, t, noise)
        emit(name, 0, m, ref, w, *horn(m, ref, w), tol)

    ones = [1.0] * 8
    for i, angle in enumerate((0.0, 35.0, 179.999, 180.0)):
        free(f"free-noisy-{i}", cloud(rng, 8, (1.0, 1.0, 1.0)), ones, angle, 1e-3, 1e-14)
    for i, thin in enumerate((1e-2, 1e-3, 3e-4)):
        free(f"free-thin-{i}", cloud(rng, 8, (1.0, thin, thin)), ones, 70.0, 1e-5, 1e-14)
    free("free-heavy", cloud(rng, 8, (1.0, 1.0, 1.0)), [1e6, 1e6] + [1.0] * 6, 70.0, 1e-4, 1e-14)
    free("free-coplanar", cloud(rng, 8, (1.0, 1.0, 0.0)), ones, 100.0, 1e-4, 1e-14)
    free("free-mirrored", cloud(rng, 8, (3.0, 2.0, 1.0)), ones, 20.0, 1e-4, 1e-13, mirror=True)
    free("free-far", cloud(rng, 8, (1.0, 1.0, 1.0), (600.0, -800.0, 50.0)), ones, 50.0, 1e-4, 3e-12)

    for i, angle in enumerate(("0", "90", "179.999999999", "180", "-133")):
        for size, noise, at, tol in ((1.0, 1e-3, 0.0, 1e-14), (10.0, 1e-3, 0.0, 1e-13), (1.0, 0.1, 0.0, 1e-14),
                                     (10.0, 1e-3, 1000.0, 5e-12)):
            m = cloud(rng, 10, (size, size, size), (at, -at, 0.0))
            w = [rng.choice((0.5, 1.0, 2.0)) for _ in range(10)]
            ref = moved(rng, m, zyx(D(0), D(0), D(angle) * PI / 180), [D("0.1"), D("0.2"), D("0.3")], noise)
            emit(f"planar-{i}-{size:g}-{noise:g}-{at:g}", 0b011000, m, ref, w, *planar(m, ref, w), tol)

    for mask in range(1, 63):
        for k in range(3):
            lim = (180.0, 78.0, 180.0)
            ang = [D(0) if mask >> (3 + i) & 1 else D(rng.uniform(-lim[i], lim[i])) * PI / 180 for i in range(3)]
            t = [D(0) if mask >> i & 1 else D(rng.uniform(-2.0, 2.0)) for i in range(3)]
            at = ((0.0, 0.0, 0.0), (3.0, -2.0, 1.0), (40.0, 10.0, -30.0))[k]
            m = cloud(rng, 6, (1.0, 0.7, 0.4), at)
            r = zyx(*ang)
            emit(f"mask-{mask:02}-{k}", mask, m, moved(rng, m, r, t, 0.0), [1.0] * 6, r, t, (1e-13, 1e-13, 5e-13)[k])
    return "\n".join(out) + "\n"


def main():
    stale = []
    for name, text in (("pairs_known.json", known()), ("pairs_hard.tsv", hard())):
        path = HERE / name
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != text.encode():
                stale.append(name)
        else:
            path.write_bytes(text.encode())
    if stale:
        print(f"stale: {', '.join(stale)}; run make_pairs_fixtures.py", file=sys.stderr)
        return 1
    print("aln/xfm pairs fixtures: ok")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
