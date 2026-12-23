#!/usr/bin/env python3
"""Independent reference for KRN.LSQ.AXIS.TORUS (least-squares torus) fixtures (CC-BY-4.0 project data).

Writes fixtures/fit/axis-torus-v1/cases.txt. Nothing here runs the Rust code: stdlib only, every value in
Decimal at 60 digits, never with the platform libm.

1. A planted torus has a centre c, a unit axis n, a major radius R and a minor radius r. Points are drawn
   evenly over the angles of the sweep about the axis and of the tube's section, moved along the normal by
   noise uniform in [-sqrt(3), sqrt(3)] micrometres (standard deviation 1 um), and rounded once to binary64.
2. The reference is the least-squares torus of the rounded points: Gauss-Newton from the planted one. The
   residual of a point is the distance from the nearest point of the circle of tube centres less r, with that
   point computed (the Rust module has a closed formula). The Jacobian is that of central differences with a
   step of 1e-20 over (rotation about two axes, shift, R, r), computed three times and then kept, until a
   step is below 1e-35.
3. sigma is 1e-6 m times the square roots of the diagonal of (J^T J)^-1. The script checks the claim of AC-1
   on its own fit: every parameter is within 3 sigma of the planted one.

Lines (hex = 16 lowercase hex digits of an IEEE-754 double):
  case <name>
  points <x y z per point>
  major <hex>  minor <hex>                       given radii (optional)
  truth <c 3> <n 3> <R> <r>
  ref <c 3> <n 3> <R> <r> <rms>
  sigma <axis> <centre across> <centre along> <R> <r>    axis and across: root of the sum of two squares
  expect ok | insufficient_coverage | r_over_R
  end
"""

import random
import sys
from decimal import Decimal
from pathlib import Path

from make_ell_fixtures import D0, D1, PI, basis, cross, dec, dot, dsum, hx, hxs, inverse, noise, norm, offset
from make_ell_fixtures import rand_dir, rounded, sign_norm, sin_cos, solve, u01, unit

HERE = Path(__file__).parent
H = Decimal(10) ** -20
UM = Decimal("1e-6")


def add(a, k, b):
    return [x + k * y for x, y in zip(a, b)]


def distance(q, c, n, major, minor):
    """From the nearest point of the circle of tube centres."""
    w = add(q, -1, c)
    flat = add(w, -dot(w, n), n)
    foot = add(c, major / norm(flat), flat)
    return norm(add(q, -1, foot)) - minor


def moved(g, x, free):
    """The torus g = (c, n, R, r) after the change x of the free parameters."""
    c, n, major, minor = g
    e1, e2 = basis(n)
    x = list(x)
    turn = add(add([D0] * 3, x[0], e1), x[1], e2)
    shift = add(add(add([D0] * 3, x[2], e1), x[3], e2), x[4], n)
    rest = x[5:]
    d_major = rest.pop(0) if free[0] else D0
    d_minor = rest.pop(0) if free[1] else D0
    return add(c, 1, shift), unit(add(n, 1, turn)), major + d_major, minor + d_minor


def gauss_newton(pts, g, free):
    n = 5 + sum(free)
    jac = None
    for step in range(200):
        r = [distance(q, *g) for q in pts]
        if step < 3:
            cols = []
            for k in range(n):
                up = moved(g, [H if i == k else D0 for i in range(n)], free)
                down = moved(g, [-H if i == k else D0 for i in range(n)], free)
                cols.append([(distance(q, *up) - distance(q, *down)) / (2 * H) for q in pts])
            jac = cols
            gram = [[dsum(a * b for a, b in zip(p, q)) for q in cols] for p in cols]
        dx = solve(gram, [-dsum(a * b for a, b in zip(col, r)) for col in jac])
        g = moved(g, dx, free)
        if max(abs(x) for x in dx) < Decimal(10) ** -35:
            u = inverse(gram)
            return g, (dsum(distance(q, *g) ** 2 for q in pts) / len(pts)).sqrt(), [u[k][k].sqrt() for k in range(n)]
    raise SystemExit("the reference does not converge")


def case(name, major, minor, arc, sweep, n, far, given=(False, False), expect="ok", start=None, ratio=False):
    rng = random.Random(f"axis-torus-v1/{name}")
    major, minor, sweep = dec(major), dec(minor), dec(sweep) * PI / 180
    axis = rand_dir(rng)
    c = offset(rng, dec(far))
    e1, e2 = basis(axis)
    first = 2 * PI * u01(rng) if start is None else dec(start) * PI / 180
    pts = []
    for _ in range(n):
        sa, ca = sin_cos(sweep * u01(rng))
        sb, cb = sin_cos(first + dec(arc) * PI / 180 * u01(rng))
        out = add([ca * x for x in e1], sa, e2)
        normal = add([cb * x for x in out], sb, axis)
        pts.append(rounded(add(add(c, major, out), minor + noise(rng), normal)))
    lines = [f"case {name}", "points " + " ".join(hx(float(x)) for p in pts for x in p)]
    if given[0]:
        lines.append(f"major {hxs([major])}")
    if given[1]:
        lines.append(f"minor {hxs([minor])}")
    if expect == "ok":
        truth = (c, axis, major, minor)
        free = [not x for x in given]
        fit, rms, u = gauss_newton([[dec(x) for x in p] for p in pts], truth, free)
        u = [UM * x for x in u]
        across, along = (u[2] ** 2 + u[3] ** 2).sqrt(), u[4]
        rest = u[5:]
        sig = [(u[0] ** 2 + u[1] ** 2).sqrt(), across, along]
        sig += [rest.pop(0) if f else D0 for f in free]
        w = add(fit[0], -1, c)
        off = [norm(cross(fit[1], axis)), norm(add(w, -dot(w, axis), axis)), abs(dot(w, axis))]
        off += [abs(fit[2] - major), abs(fit[3] - minor)]
        if any(a > 3 * b for a, b in zip(off, sig)):
            raise SystemExit(f"{name}: the reference is not within 3 sigma")
        lines.append("truth " + hxs(list(c) + list(sign_norm(axis)) + [major, minor]))
        lines.append("ref " + hxs(list(fit[0]) + list(sign_norm(fit[1])) + [fit[2], fit[3], rms]))
        lines.append("sigma " + hxs(sig))
    lines += [f"expect {expect}", "end"]
    return "\n".join(lines)


def render():
    out = ["# Generated by make_axis_torus_fixtures.py; do not edit."]
    for name, major, minor, arc, sweep, n, far in [
        ("full-small", "0.005", "0.0005", 360, 360, 120, "0.01"),
        ("full-large", "0.2", "0.02", 360, 360, 120, "0.3"),
        ("full-fat", "0.02", "0.015", 360, 360, 120, "0.05"),
        ("full-far", "0.03", "0.004", 360, 360, 120, "100"),
        ("half-sweep", "0.05", "0.01", 360, 180, 120, "0.1"),
        ("quarter-small", "0.005", "0.001", 90, 360, 160, "0.02"),
        ("quarter-large", "0.2", "0.01", 90, 360, 160, "0.2"),
        ("quarter-shaft", "0.025", "0.002", 90, 360, 160, "0.05"),
        ("quarter-quarter", "0.05", "0.02", 90, 90, 200, "0.1"),
        ("eighth", "0.04", "0.005", 45, 360, 200, "0.1"),
    ]:
        out.append(case(name, major, minor, arc, sweep, n, far))
    out.append(case("given-major", "0.03", "0.004", 90, 360, 120, "0.1", given=(True, False)))
    out.append(case("given-minor", "0.03", "0.004", 90, 360, 120, "0.1", given=(False, True)))
    out.append(case("given-both", "0.03", "0.004", 90, 180, 120, "0.1", given=(True, True)))
    for k, sweep in enumerate((360, 180, 90)):
        out.append(case(f"arc-10-{k}", "0.03", "0.004", 10, sweep, 200, "0.1", expect="insufficient_coverage"))
    # The outer part of a spindle torus: its circle of tube centres is smaller than the tube.
    out.append(case("spindle", "0.01", "0.03", 120, 360, 200, "0.1", expect="r_over_R", start=-60))
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    path = HERE / "axis-torus-v1" / "cases.txt"
    text = render()
    if "--check" in sys.argv:
        if not path.is_file() or path.read_text(encoding="ascii") != text:
            raise SystemExit("axis-torus-v1: stale")
    else:
        path.parent.mkdir(exist_ok=True)
        path.write_text(text, encoding="ascii", newline="\n")
