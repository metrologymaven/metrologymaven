#!/usr/bin/env python3
"""Independent reference for ALN.RPS.VECTOR.LOOP; writes panel_hits.json.

Stdlib only (fractions, decimal, json). Shares no code with the Rust crates: every expected
value is either an input of the synthetic construction (a known rigid placement of the panel)
or the least-squares optimum computed here by a separate Gauss-Newton in 70-digit decimal
arithmetic. Written from spec/aln/rps/vector/loop/NODE.md (AC-1, REQ-002, REQ-006, REQ-007).
All data is invented (CC0-1.0, project-authored); nothing comes from an external dataset.

Panel. A sheet-metal panel in part coordinates: a curved skin z = x^2 / 2 (radius 1 m along x)
with a side flange (the wall y = 3/8, outward normal +y) and an end flange (the wall
x = 5/8, normal +x), shifted by OFFSET = (5/4, 3/8, 7/8) m. Eight vector points:

  s1, s2, s3, s4  on the skin at x = 0, 5/12, -7/24, 8/15: the nominal vector is the exact
                  surface normal (-x, 0, 1) / sqrt(1 + x^2), which is rational for these x
                  ((0,0,1), (-5,0,12)/13, (7,0,24)/25, (-8,0,15)/17);
  f1, f2, f3      on the side flange, vector (0, 1, 0);
  e1              on the end flange, vector (1, 0, 0).

Every nominal position and vector is rounded once to binary64 (Python's float(Fraction) is
correctly rounded); everything below uses those rounded values exactly (as Fractions), so the
reference sees exactly what the solver sees.

Placement. The part sits in the machine by A(x) = R x + t with R the exact rational rotation of
the integer quaternion (400, 1, -1, 1) (about 0.496 degrees) and t = (3/4096, -1/2048, 1/2048)
m (about 1.007 mm). The measured hit of point i is A(n_i + delta_i d_i + l_i): delta_i is the
deviation along the nominal vector, l_i a lateral offset perpendicular to the exact vector
(the probe hits slightly beside the nominal position, which the deviation along the vector
does not see). It is computed exactly and rounded once. The pose the solver returns maps
measured hits to part coordinates, so for noise-free locked points it is A^-1:
R^T and -R^T t, each entry rounded once.

Cases (each is the eight points with a lock pattern and its own hits):

  exact6          s1 s2 s3 f1 f2 e1 locked (AC-1: 8 hits, 6 locked); s4 deviates +1/4096 m
                  and f3 -1/8192 m along their vectors, unlocked. Expected: the pose A^-1,
                  mode exact, the unlocked deviations delta_i |d_i|^2 + l_i . d_i (exact,
                  rounded once; |d_i| differs from 1 only by the rounding of d_i), and the
                  locked ones the same expression with delta_i = 0 (below 1e-18 m).
  lsq7            s4 locked too (delta 0): 7 locks, mode least_squares, noise-free, the same
                  expectations.
  lsq8_noisy      all eight locked with deviations k / 262144 m, k = 3 -2 1 -4 2 -1 0 3
                  (about 0.015 mm): the pose is the least-squares optimum of REQ-002, found
                  here by Gauss-Newton on the Cayley parameters s (rotation
                  C(s) = I + 2 (S + S^2) / (1 + s.s), S the cross-product matrix of s; no
                  trigonometry) and the translation, central-difference Jacobian (h = 1e-25),
                  normal equations by Gaussian elimination with partial pivoting, all in
                  70-digit decimal arithmetic, iterated until the step is below 1e-45. The
                  expected pose and deviations (C(s) m_i + t - n_i) . d_i at the optimum are
                  rounded once.

Nothing uses libm or prints a transcendental value, and every sum is an explicit loop, so the
file is the same on every platform.

Run:  python fixtures/aln/rps/vector/make_vector_fixtures.py [--check]
With --check nothing is written; exits non-zero if the output differs.
"""

import json
import sys
from decimal import Decimal as D
from decimal import localcontext
from fractions import Fraction as F
from pathlib import Path

HERE = Path(__file__).resolve().parent

OFFSET = [F(5, 4), F(3, 8), F(7, 8)]
QUAT = (400, 1, -1, 1)
TRANS = [F(3, 4096), F(-1, 2048), F(1, 2048)]
NAMES = ["s1", "s2", "s3", "s4", "f1", "f2", "f3", "e1"]


def add(a, b):
    return [a[0] + b[0], a[1] + b[1], a[2] + b[2]]


def scale(a, s):
    return [a[0] * s, a[1] * s, a[2] * s]


def dot(a, b):
    acc = a[0] * b[0]
    acc = acc + a[1] * b[1]
    acc = acc + a[2] * b[2]
    return acc


def mat_vec(r, x):
    return [dot(r[0], x), dot(r[1], x), dot(r[2], x)]


def transpose(r):
    return [[r[j][i] for j in range(3)] for i in range(3)]


def rotation(q):
    a, b, c, d = q
    n = a * a + b * b + c * c + d * d
    r = [
        [a * a + b * b - c * c - d * d, 2 * (b * c - a * d), 2 * (b * d + a * c)],
        [2 * (b * c + a * d), a * a - b * b + c * c - d * d, 2 * (c * d - a * b)],
        [2 * (b * d - a * c), 2 * (c * d + a * b), a * a - b * b - c * c + d * d],
    ]
    return [[F(x, n) for x in row] for row in r]


def exact(x):
    """The binary64 value nearest x, as an exact Fraction."""
    return F(float(x))


def panel():
    """Nominal positions, exact vectors and lateral directions (part coordinates)."""
    pts = []
    for x, y, num in (
        (F(0), F(-1, 4), [F(0), F(0), F(1)]),
        (F(5, 12), F(1, 4), [F(-5, 13), F(0), F(12, 13)]),
        (F(-7, 24), F(1, 8), [F(7, 25), F(0), F(24, 25)]),
        (F(8, 15), F(-3, 16), [F(-8, 17), F(0), F(15, 17)]),
    ):
        # The vector is the exact unit normal of z = x^2 / 2.
        assert num[0] * num[2] ** -1 == -x and dot(num, num) == 1
        lat = [num[2], F(0), -num[0]]  # in the xz-plane, perpendicular to the normal
        pts.append(([x, y, x * x / 2], num, lat, [F(0), F(1), F(0)]))
    for x, z in ((F(1, 8), F(-1, 32)), (F(-1, 4), F(-1, 16)), (F(5, 16), F(1, 64))):
        pts.append(([x, F(3, 8), z], [F(0), F(1), F(0)], [F(1), F(0), F(0)], [F(0), F(0), F(1)]))
    pts.append(([F(5, 8), F(0), F(1, 10)], [F(1), F(0), F(0)], [F(0), F(1), F(0)], [F(0), F(0), F(1)]))
    out = []
    for p, d, u, v in pts:
        assert dot(d, u) == 0 and dot(d, v) == 0 and dot(d, d) == 1
        nominal = [exact(c) for c in add(p, OFFSET)]
        vector = [exact(c) for c in d]
        out.append((nominal, vector, d, u, v))
    return out


# Lateral offsets (metres) along the two perpendicular directions, per point.
LATERAL = [
    (F(1, 2048), F(-1, 4096)),
    (F(-3, 8192), F(1, 2048)),
    (F(1, 4096), F(1, 4096)),
    (F(-1, 8192), F(3, 8192)),
    (F(1, 1024), F(-1, 8192)),
    (F(-1, 2048), F(1, 4096)),
    (F(3, 4096), F(1, 8192)),
    (F(-1, 4096), F(-1, 2048)),
]


def hits(pts, deltas):
    r = rotation(QUAT)
    out = []
    devs = []
    for (nominal, vector, _d, u, v), (a, b), delta in zip(pts, LATERAL, deltas):
        part = add(add(nominal, scale(vector, delta)), add(scale(u, a), scale(v, b)))
        out.append([float(c) for c in add(mat_vec(r, part), TRANS)])
        # Deviation along the (rounded) vector at the exact inverse placement.
        devs.append(dot([part[k] - nominal[k] for k in range(3)], vector))
    return out, devs


def inverse_placement():
    r = rotation(QUAT)
    rt = transpose(r)
    for i in range(3):
        for j in range(3):
            assert dot(r[i], r[j]) == (1 if i == j else 0)
    t = scale(mat_vec(rt, TRANS), -1)
    return rt, t


# ------------------------------------------------------------------ least squares (decimal)


def cayley(s):
    a, b, c = s
    sm = [[D(0), -c, b], [c, D(0), -a], [-b, a, D(0)]]
    s2 = [[dot(sm[i], [sm[0][j], sm[1][j], sm[2][j]]) for j in range(3)] for i in range(3)]
    k = D(2) / (D(1) + dot(s, s))
    eye = [[D(1) if i == j else D(0) for j in range(3)] for i in range(3)]
    return [[eye[i][j] + k * (sm[i][j] + s2[i][j]) for j in range(3)] for i in range(3)]


def residuals(x, ms, ns, ds):
    r = cayley(x[0:3])
    t = x[3:6]
    out = []
    for m, n, d in zip(ms, ns, ds):
        y = add(mat_vec(r, m), t)
        out.append(dot([y[k] - n[k] for k in range(3)], d))
    return out


def solve_linear(a, b):
    n = len(b)
    a = [row[:] for row in a]
    b = b[:]
    for col in range(n):
        piv = col
        for row in range(col + 1, n):
            if abs(a[row][col]) > abs(a[piv][col]):
                piv = row
        a[col], a[piv] = a[piv], a[col]
        b[col], b[piv] = b[piv], b[col]
        for row in range(col + 1, n):
            f = a[row][col] / a[col][col]
            for k in range(col, n):
                a[row][k] = a[row][k] - f * a[col][k]
            b[row] = b[row] - f * b[col]
    x = [D(0)] * n
    for row in range(n - 1, -1, -1):
        acc = b[row]
        for k in range(row + 1, n):
            acc = acc - a[row][k] * x[k]
        x[row] = acc / a[row][row]
    return x


def least_squares(ms, ns, ds):
    with localcontext() as ctx:
        ctx.prec = 70
        ms = [[dec(c) for c in m] for m in ms]
        ns = [[dec(c) for c in n] for n in ns]
        ds = [[dec(c) for c in d] for d in ds]
        x = [D(0)] * 6
        h = D("1e-25")
        for _ in range(60):
            r0 = residuals(x, ms, ns, ds)
            cols = []
            for j in range(6):
                xp = x[:]
                xm = x[:]
                xp[j] = xp[j] + h
                xm[j] = xm[j] - h
                rp = residuals(xp, ms, ns, ds)
                rm = residuals(xm, ms, ns, ds)
                cols.append([(rp[i] - rm[i]) / (2 * h) for i in range(len(r0))])
            jtj = []
            jtr = []
            for a in range(6):
                row = []
                for b in range(6):
                    acc = D(0)
                    for i in range(len(r0)):
                        acc = acc + cols[a][i] * cols[b][i]
                    row.append(acc)
                jtj.append(row)
                acc = D(0)
                for i in range(len(r0)):
                    acc = acc + cols[a][i] * r0[i]
                jtr.append(-acc)
            step = solve_linear(jtj, jtr)
            x = [x[k] + step[k] for k in range(6)]
            big = D(0)
            for s in step:
                if abs(s) > big:
                    big = abs(s)
            if big < D("1e-45"):
                break
        else:
            raise SystemExit("least squares did not converge")
        return cayley(x[0:3]), x[3:6]


def deviations_at(r, t, ms, ns, ds):
    with localcontext() as ctx:
        ctx.prec = 70
        out = []
        for m, n, d in zip(ms, ns, ds):
            mm = [dec(c) for c in m]
            y = add(mat_vec(r, mm), t)
            out.append(dot([y[k] - dec(n[k]) for k in range(3)], [dec(c) for c in d]))
        return out


# ------------------------------------------------------------------ output


def fl(v):
    return [float(x) for x in v]


def count(flags):
    n = 0
    for f in flags:
        if f:
            n += 1
    return n


def dec(x):
    """An exact binary64 value (float or Fraction of one) as a Decimal, exactly."""
    f = float(x)
    assert F(f) == F(x)
    return D(f)


def build():
    pts = panel()
    rt, t = inverse_placement()
    points = []
    for name, (nominal, vector, _d, _u, _v) in zip(NAMES, pts):
        points.append({"name": name, "nominal": fl(nominal), "vector": fl(vector)})
    cases = []
    zero = [F(0)] * 8
    exact6_d = zero[:]
    exact6_d[3] = F(1, 4096)
    exact6_d[6] = F(-1, 8192)
    lsq7_d = zero[:]
    lsq7_d[6] = F(-1, 8192)
    for name, locked, deltas in (
        ("exact6", [True, True, True, False, True, True, False, True], exact6_d),
        ("lsq7", [True, True, True, True, True, True, False, True], lsq7_d),
    ):
        hs, devs = hits(pts, deltas)
        cases.append(
            {
                "name": name,
                "locked": locked,
                "mode": "exact" if count(locked) == 6 else "least_squares",
                "hits": hs,
                "expected_rotation": [fl(row) for row in rt],
                "expected_translation": fl(t),
                "expected_deviation": [float(d) for d in devs],
            }
        )
    noisy = [F(k, 262144) for k in (3, -2, 1, -4, 2, -1, 0, 3)]
    hs, _ = hits(pts, noisy)
    ns = [p[0] for p in pts]
    ds = [p[1] for p in pts]
    r, tt = least_squares(hs, ns, ds)
    devs = deviations_at(r, tt, hs, ns, ds)
    cases.append(
        {
            "name": "lsq8_noisy",
            "locked": [True] * 8,
            "mode": "least_squares",
            "hits": hs,
            "expected_rotation": [fl(row) for row in r],
            "expected_translation": fl(tt),
            "expected_deviation": [float(d) for d in devs],
        }
    )
    return {
        "about": "ALN.RPS.VECTOR.LOOP panel cases (AC-1, REQ-002, REQ-006); see make_vector_fixtures.py",
        "licence": "CC0-1.0",
        "quaternion": list(QUAT),
        "placement_translation": fl(TRANS),
        "points": points,
        "cases": cases,
    }


def dump(obj):
    return json.dumps(obj, indent=1, ensure_ascii=True, allow_nan=False) + "\n"


def main():
    check_only = "--check" in sys.argv[1:]
    text = dump(build())
    target = HERE / "panel_hits.json"
    if check_only:
        have = target.read_bytes().decode("utf-8") if target.exists() else None
        if have != text:
            print("panel_hits.json: differs from the reference output", file=sys.stderr)
            sys.exit(1)
    else:
        target.write_bytes(text.encode("utf-8"))
    print("make_vector_fixtures: " + ("ok" if check_only else "written"))


if __name__ == "__main__":
    main()
