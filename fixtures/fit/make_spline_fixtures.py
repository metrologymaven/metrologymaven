#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.CURVE.SPLINE (smoothing spline) fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/spline-v1/cases.txt. Nothing here runs the Rust code: stdlib only, every value in Decimal
at 60 digits, never with the platform libm.

1. A planted B-spline curve winds about an axis at random in space, 30 mm from it, with control points about 35
   degrees apart, moved by some percent, and closer together at the ends, so that it runs at nearly the same
   speed throughout. (Where it does not, a fit from the lengths along the points can end in another minimum.)
   Points lie on it at nearly even parameters, the first and the last one at its
   ends, each moved by noise uniform in [-sqrt(3), sqrt(3)] times 1 micrometre in each coordinate, and rounded
   once to binary64.
2. The knots are even, given, or by the averaging rule, which needs the points: then curve and knots are made in
   turn until the knots stay.
3. The reference is the curve with the least sum of squared distances plus lambda times the integral of the
   squared second derivative: Newton steps from the planted one, with all second derivatives, for the control
   points and the parameter of each point, the first and the last one held at 0 and 1. The basis functions are those of the
   recursion of Cox and de Boor, their derivatives by the recursion for differences, and the integral is by the
   closed Newton-Cotes rule of seven points, which is exact here.
4. sigma is 1e-6 m times the root of the sum over the three coordinates of the diagonal of the inverse of the matrix
   without the second derivatives of the curve, for each control point. Without lambda the script checks the claim of AC-1 on its own fit: every control point is
   within 3 sigma of the planted one.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  degree <p>
  rule uniform <n> | averaging <n> | explicit <hex>...
  lambda <hex>
  points <x y z per point>
  plane <point 3> <normal 3>         projection plane (optional)
  knots <hex>...                     all of them
  truth <x y z per control point>
  ref <x y z per control point>
  numbers <rms> <bending>            of the distances, and the integral
  sigma <one per control point>
  end
"""

import random
import sys
from decimal import Decimal
from pathlib import Path

from make_ell_fixtures import D0, D1, basis, dec, dot, dsum, fl, hx, hxs, inverse, noise, norm, offset
from make_ell_fixtures import rand_dir, rounded, sin_cos, solve, u01, unit

HERE = Path(__file__).parent
MM = Decimal("1e-3")
DEG = Decimal("0.01745329251994329576923690768488612713442871888541725456")
COTES = [Decimal(w) / 840 for w in (41, 216, 27, 272, 27, 216, 41)]


def add(a, k, b):
    return [x + k * y for x, y in zip(a, b)]


def functions(t, p, u, order):
    """The values and derivatives of all basis functions of degree p at u."""
    n = len(t) - p - 1
    if order == 0 and p == 0:
        last = max(j for j in range(len(t) - 1) if t[j] < t[j + 1])
        at = last if u >= t[last + 1] else max(j for j in range(len(t) - 1) if t[j] <= u < t[j + 1])
        return [D1 if j == at else D0 for j in range(len(t) - 1)]
    low = functions(t, p - 1, u, order - 1 if order else 0)
    out = []
    for i in range(n):
        a, b = t[i + p] - t[i], t[i + p + 1] - t[i + 1]
        if order:
            out.append(p * ((low[i] / a if a else D0) - (low[i + 1] / b if b else D0)))
        else:
            out.append((low[i] * (u - t[i]) / a if a else D0) + (low[i + 1] * (t[i + p + 1] - u) / b if b else D0))
    return out


def at(c, f):
    return [dsum(x * p[k] for x, p in zip(f, c) if x) for k in range(3)]


def bending(t, p):
    n = len(t) - p - 1
    g = [[D0] * n for _ in range(n)]
    if p < 2:
        return g
    ends = sorted(set(t))
    for a, b in zip(ends, ends[1:]):
        # The derivative jumps at a knot: the values are those of the span, from a point inside it.
        inner = [a + (b - a) * (k + 1) / 8 for k in range(7)]
        rows = [functions(t, p, x, 2) for x in inner]
        for k, w in enumerate(COTES):
            x = a + (b - a) * k / 6
            f = [D0] * n
            for j, y in enumerate(inner):
                l = D1
                for m, z in enumerate(inner):
                    if m != j:
                        l = l * (x - z) / (y - z)
                f = add(f, l, rows[j])
            for i in range(n):
                for j in range(n):
                    if f[i] and f[j]:
                        g[i][j] += w * (b - a) * f[i] * f[j]
    return g


def fitted(pts, c, t, p, u, lam):
    n = len(c)
    g = bending(t, p)
    for step in range(100):
        a = [[lam * g[i // 3][j // 3] if i % 3 == j % 3 else D0 for j in range(3 * n)] for i in range(3 * n)]
        right = [-lam * dsum(g[i][j] * c[j][k] for j in range(n)) for i in range(n) for k in range(3)]
        gauss = [list(row) for row in a]
        slide = []
        for i, q in enumerate(pts):
            f, f1 = functions(t, p, u[i], 0), functions(t, p, u[i], 1)
            d1 = at(c, f1)
            r = add(q, -1, at(c, f))
            held = i in (0, len(pts) - 1)
            h = dot(d1, d1) - (dot(r, at(c, functions(t, p, u[i], 2))) if p > 1 else D0)
            on = [j for j in range(n) if f[j] or f1[j]]
            # Second derivatives of half the square: by the control points, by both, and h by the parameter.
            both = {j: [f[j] * d1[x] - f1[j] * r[x] for x in range(3)] for j in on}
            slide.append((both, h, dot(d1, r), held))
            for j in on:
                for x in range(3):
                    right[3 * j + x] += f[j] * r[x] - (D0 if held else both[j][x] * dot(d1, r) / h)
                    for k in on:
                        for y in range(3):
                            same = f[j] * f[k] if x == y else D0
                            a[3 * j + x][3 * k + y] += same - (D0 if held else both[j][x] * both[k][y] / h)
                            gauss[3 * j + x][3 * k + y] += same - (
                                D0 if held else f[j] * f[k] * d1[x] * d1[y] / dot(d1, d1)
                            )
        dx = solve(a, right)
        dc = [dx[3 * j : 3 * j + 3] for j in range(n)]
        moved = D0
        for i, (both, h, along, held) in enumerate(slide):
            if not held:
                du = (along - dsum(dot(b, dc[j]) for j, b in both.items())) / h
                u[i] += du
                moved = max(moved, abs(du))
        c = [add(x, 1, d) for x, d in zip(c, dc)]
        if max(moved, max(abs(x) for x in dx)) < Decimal(10) ** -25:
            break
    else:
        raise SystemExit("the reference does not converge")
    gram_inverse = inverse(gauss)
    if not all(0 <= x <= 1 for x in u):
        raise SystemExit("a point is beyond an end")
    total = dsum(dot(r, r) for i, q in enumerate(pts) for r in [add(q, -1, at(c, functions(t, p, u[i], 0)))])
    bend = dsum(g[i][j] * dot(c[i], c[j]) for i in range(n) for j in range(n))
    sigma = [dsum(gram_inverse[3 * j + k][3 * j + k] for k in range(3)).sqrt() for j in range(n)]
    return c, total, bend, sigma


def averaged(u, p, count):
    n = len(u)
    out = []
    for k in range(1, count + 1):
        x = Decimal(k) * n / (count + 1)
        i = int(x)
        out.append((1 - (x - i)) * u[i - 1] + (x - i) * u[i])
    return [D0] * (p + 1) + out + [D1] * (p + 1)


def lengths(pts):
    s = [D0]
    for a, b in zip(pts, pts[1:]):
        s.append(s[-1] + norm(add(b, -1, a)))
    return [x / s[-1] for x in s]


def case(name, p, rule, n, lam="0", far="0.3", plane=False):
    rng = random.Random(f"spline-v1/{name}")
    kind, given = rule
    count = len(given) if kind == "explicit" else given
    axis = rand_dir(rng)
    e1, e2 = basis(axis)
    origin = offset(rng, dec(far))
    shape = [(Decimal("0.98") + Decimal("0.04") * u01(rng), (2 * u01(rng) - 1) / 50) for _ in range(count + p + 1)]
    if plane:
        flat = unit([dec(fl(x)) for x in axis])
        place = rounded(offset(rng, D1))
        down = lambda q: add(q, -dot(add(q, -1, place), flat), flat)

    def control(t):
        """At the mean of the knots of each one, so that the curve runs at nearly the same speed throughout."""
        c = []
        for j, (r, shift) in enumerate(shape):
            x = (dsum(t[j + 1 : j + p + 1]) / p + shift / (count + p)) * (count + p)
            s, k = sin_cos(35 * x * DEG)
            q = add(add(add(origin, 30 * MM * r * k, e1), 30 * MM * r * s, e2), 0 if plane else 5 * MM * x, axis)
            c.append(rounded(q))
        return [down(q) for q in c] if plane else c

    u = [(Decimal(i) + Decimal("0.4") * (2 * u01(rng) - 1) * (0 < i < n - 1)) / (n - 1) for i in range(n)]
    ends = lambda inner: [D0] * (p + 1) + inner + [D1] * (p + 1)
    shake = [[noise(rng) for _ in range(3)] for _ in range(n)]
    if kind == "uniform":
        t = ends([Decimal(k) / (count + 1) for k in range(1, count + 1)])
    elif kind == "explicit":
        given = [dec(x) for x in given]
        t = ends([dec(fl(x)) for x in given])
    else:
        t = ends([Decimal(k) / (count + 1) for k in range(1, count + 1)])
        for _ in range(800):
            c = control(t)
            pts = [add(at(c, functions(t, p, x, 0)), 1, s) for x, s in zip(u, shake)]
            new = averaged(lengths(pts), p, count)
            done = max(abs(a - b) for a, b in zip(new, t)) < Decimal(10) ** -15
            t = new
            if done:
                break
        else:
            raise SystemExit(f"{name}: the knots do not come to rest")
    c = control(t)
    pts = [rounded(add(at(c, functions(t, p, x, 0)), 1, s)) for x, s in zip(u, shake)]
    if kind == "averaging":
        t = averaged(lengths([down(q) for q in pts] if plane else pts), p, count)
    lines = [f"case {name}", f"degree {p}"]
    lines.append(f"rule {kind} " + (hxs(given) if kind == "explicit" else str(count)))
    lines.append(f"lambda {hxs([dec(repr(float(lam)))])}")
    lines.append("points " + " ".join(hx(fl(x)) for q in pts for x in q))
    if plane:
        lines.append("plane " + hxs(place + [dec(fl(x)) for x in axis]))
        pts = [down(q) for q in pts]
    lam_ = Decimal(float(lam))
    fit, total, bend, sigma = fitted(pts, [list(q) for q in c], t, p, list(u), lam_)
    sigma = [Decimal("1e-6") * s for s in sigma]
    if not lam_:
        for i, (a, b, s) in enumerate(zip(fit, c, sigma)):
            if norm(add(a, -1, b)) > 3 * s:
                raise SystemExit(f"{name}: control point {i} is not within 3 sigma")
    lines.append("knots " + hxs(t))
    lines.append("truth " + hxs([x for q in c for x in q]))
    lines.append("ref " + hxs([x for q in fit for x in q]))
    lines.append("numbers " + hxs([(total / n).sqrt(), bend]))
    lines.append("sigma " + hxs(sigma))
    lines.append("end")
    return "\n".join(lines)


def render():
    out = ["# Generated by make_spline_fixtures.py; do not edit."]
    out.append(case("cubic", 3, ("uniform", 5), 80))
    out.append(case("one-piece", 3, ("uniform", 0), 30))
    out.append(case("averaging-12", 3, ("averaging", 12), 130))
    out.append(case("square", 2, ("uniform", 6), 80))
    out.append(case("quartic", 4, ("averaging", 6), 120))
    out.append(case("quintic", 5, ("uniform", 4), 90, far="5"))
    out.append(case("given-knots", 3, ("explicit", ["0.2", "0.45", "0.45", "0.7"]), 90))
    out.append(case("in-plane", 3, ("uniform", 4), 80, plane=True))
    out.append(case("smooth", 3, ("uniform", 8), 100, lam="1e-12"))
    out.append(case("smoother", 3, ("uniform", 8), 100, lam="1e-11"))
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    path = HERE / "spline-v1" / "cases.txt"
    text = render()
    if "--check" in sys.argv:
        if not path.is_file() or path.read_text(encoding="ascii") != text:
            raise SystemExit("spline-v1: stale")
    else:
        path.parent.mkdir(exist_ok=True)
        path.write_text(text, encoding="ascii", newline="\n")
