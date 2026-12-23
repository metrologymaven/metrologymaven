#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.CURVE.POLY (least-squares polyline) fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/poly-v1/cases.txt. Nothing here runs the Rust code: stdlib only, every value in Decimal
at 60 digits, never with the platform libm.

1. A planted zig-zag has k vertices in a plane at random in space. Its segments have different lengths and go
   forward along one direction, 20 to 60 degrees to one side and the other in turn, so that it never comes near
   itself. Points lie along it, the first and the last one at its ends, each moved by noise uniform in
   [-sqrt(3), sqrt(3)] times 2 micrometres in each coordinate, and rounded once to binary64.
2. The reference is the least-squares polyline of the rounded points, from the planted one: Gauss-Newton on the
   vectors from the nearest point of the nearest segment, with a Jacobian of central differences with a step
   of 1e-20 (the Rust module has no differences and solves for distances across a segment). An end that is not
   given moves across its segment only, which has no end there while the solver runs; then it is put to the
   outermost foot. With a projection plane the points are projected, and the vertices stay in the plane.
3. sigma is 2e-6 m times the root of the sum of the diagonal of (J^T J)^-1 for the directions of each vertex,
   and for a free end the noise of its outermost point along the segment. The script checks the claim of AC-1 on
   its own fit: every vertex is within 3 sigma of the planted one.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  vertices <k>
  points <x y z per point>
  first <3 hex>, last <3 hex>        given ends (optional)
  plane <point 3> <normal 3>         projection plane (optional)
  truth <x y z per vertex>
  ref <x y z per vertex>
  rms <hex>                          of the distances
  sigma <one per vertex>
  expect ok | <what the refusal says>
  end
"""

import random
import sys
from decimal import Decimal
from pathlib import Path

from make_ell_fixtures import D0, D1, basis, cross, dec, dot, dsum, fl, hx, hxs, inverse, noise, norm, offset
from make_ell_fixtures import rand_dir, rounded, sin_cos, solve, u01, unit

HERE = Path(__file__).parent
H = Decimal(10) ** -20
UM = Decimal("1e-6")
MM = Decimal("1e-3")
DEG = Decimal("0.01745329251994329576923690768488612713442871888541725456")


def add(a, k, b):
    return [x + k * y for x, y in zip(a, b)]


def gap(q, a, b, open_a, open_b):
    """The vector to q from the nearest point of the segment a to b, which can be without an end."""
    e = add(b, -1, a)
    t = dot(add(q, -1, a), e) / dot(e, e)
    t = D0 if t < 0 and not open_a else D1 if t > 1 and not open_b else t
    return add(add(q, -1, a), -t, e), t


def nearest(pts, v, given):
    m = len(v) - 1
    of = []
    for q in pts:
        d = [
            dot(g, g)
            for j in range(m)
            for g in [gap(q, v[j], v[j + 1], j == 0 and not given[0], j == m - 1 and not given[1])[0]]
        ]
        of.append(min(range(m), key=lambda j: (d[j], j)))
    return of


def fitted(pts, v, given, normal):
    k = len(v)
    dirs = []
    for i in range(k):
        if i == 0 and given[0] or i == k - 1 and given[1]:
            dirs.append([])
        elif i in (0, k - 1):
            along = unit(add(v[1], -1, v[0]) if i == 0 else add(v[-1], -1, v[-2]))
            dirs.append([cross(normal, along)] if normal else list(basis(along)))
        else:
            dirs.append(list(basis(normal)) if normal else [[Decimal(int(a == b)) for a in range(3)] for b in range(3)])
    index = [(i, d) for i in range(k) for d in dirs[i]]
    at = {i: [c for c, (j, _) in enumerate(index) if j == i] for i in range(k)}
    n = len(index)
    of, back = None, None
    for step in range(200):
        now = nearest(pts, v, given)
        fresh = step < 2 or now != of
        of = now
        ends = lambda j: (j == 0 and not given[0], j == k - 2 and not given[1])
        r = [gap(q, v[j], v[j + 1], *ends(j))[0] for q, j in zip(pts, of)]
        # The gradient needs the Jacobian of this place; the matrix of the step can be an old one.
        jac = []
        for q, j in zip(pts, of):
            row = {}
            for c in at[j] + at[j + 1]:
                i, d = index[c]
                up, down = [
                    gap(q, *[add(v[x], s if x == i else 0, d) for x in (j, j + 1)], *ends(j))[0] for s in (H, -H)
                ]
                row[c] = [(a - b) / (2 * H) for a, b in zip(up, down)]
            jac.append(row)
        if fresh:
            gram = [[D0] * n for _ in range(n)]
            for row in jac:
                for a, x in row.items():
                    for b, y in row.items():
                        gram[a][b] += dot(x, y)
            back = inverse(gram)
        g = [D0] * n
        for row, e in zip(jac, r):
            for a, x in row.items():
                g[a] -= dot(x, e)
        dx = [dot(row, g) for row in back]
        v = list(v)
        for (i, d), x in zip(index, dx):
            v[i] = add(v[i], x, d)
        if max(abs(x) for x in dx) < Decimal(10) ** -32:
            break
    else:
        raise SystemExit("the reference does not converge")
    a, b, c, d = v[0], v[1], v[-2], v[-1]
    if not given[0]:
        v[0] = add(a, min(gap(q, a, b, True, True)[1] for q, j in zip(pts, of) if j == 0), add(b, -1, a))
    if not given[1]:
        v[-1] = add(c, max(gap(q, c, d, True, True)[1] for q, j in zip(pts, of) if j == k - 2), add(d, -1, c))
    # With its ends where they are now, no point is beyond them.
    total = dsum(dot(g, g) for q in pts for g in [min((gap(q, v[j], v[j + 1], False, False)[0] for j in range(k - 1)),
                                                      key=lambda g: dot(g, g))])
    if abs(total - dsum(dot(g, g) for g in r)) > Decimal(10) ** -25:
        raise SystemExit("a point is beyond an end")
    sigma = []
    for i in range(k):
        s = dsum(back[c][c] for c in at[i])
        if i in (0, k - 1) and not given[i > 0]:
            s += 1
        sigma.append(2 * UM * s.sqrt())
    return v, (total / len(pts)).sqrt(), sigma


def zigzag(rng, k, far):
    normal = rand_dir(rng)
    e1, e2 = basis(normal)
    p = offset(rng, dec(far))
    v = [p]
    for j in range(k - 1):
        s, c = sin_cos((20 + 40 * u01(rng)) * DEG)
        step = (4 + 16 * u01(rng)) * MM
        p = add(add(p, step * c, e1), step * s * (1 if j % 2 else -1), e2)
        v.append(p)
    return v, normal


def case(name, k, each, far="0.3", ends=(False, False), plane=False, expect="ok", swap=None):
    rng = random.Random(f"poly-v1/{name}")
    v, normal = zigzag(rng, k, far)
    ends = tuple(ends)
    v = [rounded(p) if i == 0 and ends[0] or i == k - 1 and ends[1] else p for i, p in enumerate(v)]
    clean = [v[0]]
    for a, b in zip(v, v[1:]):
        # Even steps with the last point short of the corner, moved by up to 0.3 of a step.
        for i in range(each):
            t = (Decimal(i) + 1 - Decimal("0.3") * u01(rng) * (i + 1 < each)) / each
            if b is not v[-1] and i + 1 == each:
                t -= Decimal("0.2") / each
            clean.append(add(a, t, add(b, -1, a)))
    pts = [rounded([x + 2 * noise(rng) for x in p]) for p in clean]
    if swap:
        i, j = swap
        pts[i], pts[j] = pts[j], pts[i]
    lines = [f"case {name}", f"vertices {k}", "points " + " ".join(hx(fl(x)) for p in pts for x in p)]
    if ends[0]:
        lines.append("first " + hxs(v[0]))
    if ends[1]:
        lines.append("last " + hxs(v[-1]))
    flat = None
    if plane:
        # Parallel to that of the zig-zag, and somewhere else.
        flat, origin = unit([dec(fl(x)) for x in normal]), rounded(offset(rng, D1))
        lines.append("plane " + hxs(origin + [dec(fl(x)) for x in normal]))
        down = lambda p: add(p, -dot(add(p, -1, origin), flat), flat)
        pts, v = [down(p) for p in pts], [down(p) for p in v]
    if expect == "ok":
        fit, rms, sigma = fitted(pts, v, ends, flat)
        for i, (a, b, s) in enumerate(zip(fit, v, sigma)):
            if norm(add(a, -1, b)) > 3 * s:
                raise SystemExit(f"{name}: vertex {i} is not within 3 sigma")
        lines.append("truth " + hxs([x for p in v for x in p]))
        lines.append("ref " + hxs([x for p in fit for x in p]))
        lines.append("rms " + hxs([rms]))
        lines.append("sigma " + hxs(sigma))
    lines += [f"expect {expect}", "end"]
    return "\n".join(lines)


def render():
    out = ["# Generated by make_poly_fixtures.py; do not edit."]
    out.append(case("line", 2, 12))
    out.append(case("one-bend", 3, 10))
    out.append(case("few", 5, 8))
    out.append(case("sparse", 6, 3))
    out.append(case("some", 10, 10, far="2"))
    out.append(case("many", 20, 9))
    out.append(case("most", 50, 8, far="1"))
    out.append(case("far", 8, 12, far="10"))
    out.append(case("in-plane", 7, 10, plane=True))
    out.append(case("in-plane-ends", 6, 10, plane=True, ends=(True, True)))
    out.append(case("both-ends", 6, 10, ends=(True, True)))
    out.append(case("first-end", 5, 10, ends=(True, False)))
    out.append(case("line-ends", 2, 12, ends=(False, True)))
    for name, k, each, swap in [
        ("swapped-bend", 3, 10, (4, 16)),
        ("swapped-few", 5, 8, (3, 29)),
        ("swapped-many", 20, 9, (20, 150)),
        ("swapped-most", 50, 8, (100, 260)),
        ("swapped-near", 10, 10, (31, 52)),
    ]:
        out.append(case(name, k, each, expect="not_ordered", swap=swap))
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    path = HERE / "poly-v1" / "cases.txt"
    text = render()
    if "--check" in sys.argv:
        if not path.is_file() or path.read_text(encoding="ascii") != text:
            raise SystemExit("poly-v1: stale")
    else:
        path.parent.mkdir(exist_ok=True)
        path.write_text(text, encoding="ascii", newline="\n")
