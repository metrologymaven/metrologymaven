#!/usr/bin/env python3
"""Independent reference for KRN.ENV.TAN.LINE (tangential line, all variants) and for the constrained L2
plane of KRN.ENV.TAN.PLANE with a free normal (CC-BY-4.0 project data).

Writes fixtures/fit/tan-line-v1/cases.txt and fixtures/fit/tan-l2-v1/cases.txt. Nothing here runs the
Rust code: stdlib only, Decimal at 60 digits on the exact values of the binary64 points.

The depth of a point for an outward unit normal n is `max_j p_j.n - p_i.n`, and an objective is the
largest depth, the sum of the depths or the sum of their squares: it is evaluated as that, for a list of
normals that holds the optimum, and the smallest value wins. No hull and no exchange:

- the largest depth and the sum of the depths are concave between directions in which two points are
  equally far, so the normals across every pair of points are enough (line);
- the sum of squares with the centroid as origin is `N (p_v.n)^2 + n'S n` while point v is the farthest,
  a quadratic form: its minimum over all n is the eigenvector of the smallest eigenvalue of `S + N p_v
  p_v'` (one contact); over the n perpendicular to a pair (two contacts) that of the form in the plane
  across the pair; and three contacts leave one n. All of them are tried, for every point, pair and
  triple.

Only normals with a positive product with the outward direction count. Contacts are the points with a
depth below 1e-30 m.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  points <x y z per point>
  plane <p 3 hex> <n 3 hex>          line only, optional: default z = 0
  outward <3 hex>
  minimax|l1|l2 <objective hex> <outward normal in space, 3 hex> <contacts,...[;contacts,...]>
  end
Several contact sets are the ones of equal objectives.
"""

import itertools
import random
import sys
from decimal import Decimal, getcontext
from pathlib import Path

from make_ell_fixtures import D0, D1, basis, cross, dec, dot, fl, hx, hxs, rounded, u01, unit

HERE = Path(__file__).parent
getcontext().prec = 60
TINY = Decimal(10) ** -30
UM = Decimal("1e-6")


def add(p, q, s=D1):
    return [a + s * b for a, b in zip(p, q)]


def depths(pts, n):
    t = [dot(p, n) for p in pts]
    top = max(t)
    return [top - x for x in t]


def objective(name, d):
    if name == "minimax":
        return max(d)
    return sum(d, D0) if name == "l1" else sum((x * x for x in d), D0)


def smallest_vector(m):
    """The unit eigenvector of the smallest eigenvalue of a symmetric matrix, by Jacobi rotations."""
    n = len(m)
    a = [r[:] for r in m]
    v = [[D1 if i == j else D0 for j in range(n)] for i in range(n)]
    for _ in range(60):
        off = max((abs(a[i][j]), i, j) for i in range(n) for j in range(n) if i < j)
        if off[0] <= Decimal(10) ** -55 * max(abs(a[i][i]) for i in range(n)):
            break
        _, p, q = off
        th = (a[q][q] - a[p][p]) / (2 * a[p][q])
        t = (D1 if th >= 0 else -D1) / (abs(th) + (th * th + 1).sqrt())
        c = 1 / (t * t + 1).sqrt()
        s = t * c
        for k in range(n):
            a[k][p], a[k][q] = c * a[k][p] - s * a[k][q], s * a[k][p] + c * a[k][q]
        for k in range(n):
            a[p][k], a[q][k] = c * a[p][k] - s * a[q][k], s * a[p][k] + c * a[q][k]
        for k in range(n):
            v[k][p], v[k][q] = c * v[k][p] - s * v[k][q], s * v[k][p] + c * v[k][q]
    k = min(range(n), key=lambda i: a[i][i])
    return [v[i][k] for i in range(n)]


def quadratic(pts, v):
    """`S + N v v'` about the centroid, for the farthest point `v`."""
    n = len(pts)
    return [[sum((p[i] * p[j] for p in pts), D0) + n * v[i] * v[j] for j in range(len(v))] for i in range(len(v))]


def normals(name, pts):
    dim = len(pts[0])
    pairs = list(itertools.combinations(pts, 2))
    if dim == 2:
        out = [[p[1] - q[1], q[0] - p[0]] for p, q in pairs]
        if name == "l2":
            out += [smallest_vector(quadratic(pts, p)) for p in pts]
        return out
    out = [cross(add(q, p, -D1), add(r, p, -D1)) for p, q, r in itertools.combinations(pts, 3)]
    out += [smallest_vector(quadratic(pts, p)) for p in pts]
    for p, q in pairs:
        e1, e2 = basis(unit(add(q, p, -D1)))
        flat = [[dot(x, e1), dot(x, e2)] for x in pts]
        # The farthest point has the coordinates of the pair in that plane.
        n = smallest_vector(quadratic(flat, [dot(p, e1), dot(p, e2)]))
        out.append([n[0] * a + n[1] * b for a, b in zip(e1, e2)])
    return out


def best(name, pts, out):
    mean = [sum(c, D0) / len(pts) for c in zip(*pts)]
    pts = [add(p, mean, -D1) for p in pts]
    found = []
    for n in normals(name, pts):
        size = sum((x * x for x in n), D0).sqrt()
        if size <= TINY:
            continue
        n = [x / size for x in n]
        side = dot(n, out)
        if abs(side) <= TINY:
            continue
        n = n if side > 0 else [-x for x in n]
        d = depths(pts, n)
        found.append((objective(name, d), n, [i for i, x in enumerate(d) if x < TINY]))
    least = min(f[0] for f in found)
    ties = [f for f in found if f[0] - least <= TINY]
    sets = sorted({tuple(f[2]) for f in ties})
    return least, ties[0][1], sets


def emit(out, name, pts, outward, variants, frame=None, plane=None):
    out.append(f"case {name}")
    out.append("points " + " ".join(hxs(p) for p in pts))
    if plane:
        out.append("plane " + hxs(plane[0] + plane[1]))
    out.append("outward " + hxs(outward))
    flat, side = pts, outward
    if frame:
        p0, e1, e2 = frame
        flat = [[dot(add(p, p0, -D1), e) for e in (e1, e2)] for p in pts]
        side = [dot(outward, e) for e in (e1, e2)]
    for v in variants:
        value, n, sets = best(v, flat, side)
        if frame:
            n = [n[0] * a + n[1] * b for a, b in zip(frame[1], frame[2])]
        words = ";".join(",".join(map(str, s)) for s in sets)
        out.append(f"{v} {hx(fl(value))} {hxs(n)} {words}")
    out.append("end")


def line_case(out, name, heights, xs=None, tilt=False, centre=(0, 0), turn="0.4"):
    """A profile: heights in micrometres over 40 mm, turned in its plane."""
    rng = random.Random(f"tan-line-v1/{name}")
    n = len(heights)
    xs = xs or [Decimal(40) * (i + (u01(rng) - Decimal("0.5")) / 3) / n / 1000 for i in range(n)]
    from make_ell_fixtures import sin_cos

    sn, cs = sin_cos(turn)
    uv = [[x * cs - h * UM * sn + dec(centre[0]), x * sn + h * UM * cs + dec(centre[1])] for x, h in zip(xs, heights)]
    side = [-sn, cs]
    if tilt:
        p0, nrm = rounded([Decimal("0.2"), Decimal("-0.1"), Decimal("0.15")]), rounded(unit([D1, 2 * D1, 2 * D1]))
        e1, e2 = basis(unit(nrm))
        plane = (p0, nrm)
    else:
        p0, plane = [D0] * 3, None
        e1, e2 = [D1, D0, D0], [D0, D1, D0]
    pts = []
    for u, v in uv:
        off = [D0, D0, (u01(rng) - Decimal("0.5")) / 100] if not tilt else [D0] * 3
        pts.append(rounded([p0[k] + u * e1[k] + v * e2[k] + off[k] for k in range(3)]))
    outward = rounded([side[0] * a + side[1] * b for a, b in zip(e1, e2)])
    emit(out, name, pts, outward, ("minimax", "l1", "l2"), (p0, e1, e2), plane)


def render_line():
    out = ["# KRN.ENV.TAN.LINE fixtures (CC-BY-4.0), generated by make_tan_line_fixtures.py; do not edit."]
    rng = random.Random("tan-line-v1")
    noise = lambda n, a=5: [a * u01(rng) for _ in range(n)]
    x = [Decimal(2 * i - 29) / 29 for i in range(30)]
    line_case(out, "rough", noise(30))
    line_case(out, "steps", [dec(int(h)) for h in noise(40)])
    line_case(out, "convex", [10 * (1 - t * t) + e / 20 for t, e in zip(x, noise(30, 1))])
    line_case(out, "concave", [10 * t * t + e / 20 for t, e in zip(x, noise(30, 1))])
    line_case(out, "tilted", noise(25), tilt=True)
    line_case(out, "far", noise(25), centre=(100, -50))
    line_case(out, "downward", noise(25), turn="3.5")
    line_case(out, "three", noise(3))
    # AC-2: exact places, not turned. Two equal high points; then crests that rock to either side.
    even = [Decimal(i) / 1024 for i in range(9)]
    line_case(out, "two-crests", [dec(h) for h in (0, 8, 1, 0, 2, 0, 1, 8, 0)], even, turn="0")
    line_case(out, "three-crests", [dec(h) for h in (0, 8, 0, 0, 16, 0, 0, 8, 0)], even, turn="0")
    return out


def render_plane():
    out = ["# KRN.ENV.TAN.PLANE, constrained L2 (CC-BY-4.0), generated by make_tan_line_fixtures.py; do not edit."]
    for name, n, form, kind in (
        ("rough", 16, 5, "even"), ("steps", 18, 4, "steps"), ("crowned", 14, 20, "crown"), ("hollow", 14, 20, "bowl"),
        ("coarse", 12, 400, "even"), ("four", 4, 5, "even"), ("far", 14, 5, "even"), ("upright", 14, 5, "even"),
    ):
        rng = random.Random(f"tan-l2-v1/{name}")
        axis = unit([Decimal(1), Decimal("0.02"), Decimal("-0.03")] if name == "upright" else [Decimal("0.1"), Decimal("-0.2"), D1])
        e1, e2 = basis(axis)
        p0 = [Decimal(100), Decimal(-50), Decimal(20)] if name == "far" else [Decimal("0.02"), Decimal("0.03"), D0]
        pts = []
        for _ in range(n):
            u, v = u01(rng) - Decimal("0.5"), u01(rng) - Decimal("0.5")
            h = {"even": u01(rng), "steps": dec(int(4 * u01(rng))) / 4, "crown": 1 - 2 * (u * u + v * v) + u01(rng) / 50,
                 "bowl": 2 * (u * u + v * v) + u01(rng) / 50}[kind]
            pts.append(rounded([p0[k] + (u * e1[k] + v * e2[k]) / 10 + h * form * UM * axis[k] for k in range(3)]))
        emit(out, name, pts, rounded(axis), ("l2",))
    return out


def main():
    bad = 0
    for name, render in (("tan-line-v1", render_line), ("tan-l2-v1", render_plane)):
        path, text = HERE / name / "cases.txt", "\n".join(render()) + "\n"
        if "--check" in sys.argv[1:]:
            ok = path.exists() and path.read_text(encoding="utf-8") == text
            print(f"{path} is {'up to date' if ok else 'stale; rerun without --check'}")
            bad += not ok
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="\n")
            print(f"wrote {path}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
